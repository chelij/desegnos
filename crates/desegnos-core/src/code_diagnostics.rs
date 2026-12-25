//! Draft-only analysis. The CSS cascade's actual recovery parser and the DOM's
//! HTML5 parser remain the authorities; no editor-only HTML/CSS grammar.
use crate::css_ast::{CssDocument,stylesheet_parser_options};
use cssparser::{Parser,ParserInput,Token};
use lightningcss::stylesheet::StyleSheet;
use std::{collections::BTreeMap,ops::Range,sync::{Arc,RwLock}};

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct DraftDiagnostic {
    /// UTF-8 byte position in the exact input buffer (not formatted PageCode).
    pub offset:usize,
    pub message:String,
}
#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct CssDraftAnalysis {
    pub diagnostics:Vec<DraftDiagnostic>,
    pub root_variables:BTreeMap<String,String>,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct VarCompletion {
    pub replace:Range<usize>,
    pub query:String,
    pub append_close:bool,
}

fn diagnostic_at(source:&str,line:u32,column:u32,message:String)->DraftDiagnostic {
    // cssparser source columns count UTF-16 units, one-based.
    let (mut start,mut rows)=(0,0);
    let mut iter=source.char_indices().peekable();
    while rows<line{
        let Some((at,ch))=iter.next()else{start=source.len();break};
        if matches!(ch,'\r'|'\n'|'\u{c}'){
            start=at+ch.len_utf8();rows+=1;
            if ch=='\r'&&iter.peek().is_some_and(|(_,c)|*c=='\n'){
                start=iter.next().unwrap().0+1;
            }
        }
    }
    let row=source[start..].split(['\r','\n','\u{c}']).next().unwrap_or_default();
    let mut units=0u32;
    let mut byte=row.len();
    for(at,ch)in row.char_indices(){
        if units>=column.saturating_sub(1){byte=at;break;}
        units+=ch.len_utf16() as u32;
    }
    DraftDiagnostic{offset:start+byte,message}
}

fn normalize(diagnostics:&mut Vec<DraftDiagnostic>){
    diagnostics.sort_by_key(|d|d.offset);
    diagnostics.dedup();
}

/// Lexical token boundaries also identify an unfinished delimiter at EOF,
/// which CSS's specified recovery parser can implicitly close. The same
/// cssparser used by lightningcss handles escapes, raw URLs, strings/comments,
/// and nested blocks, so valid payload punctuation never becomes a delimiter.
fn walk_tokens<'i,'t>(source:&str,parser:&mut Parser<'i,'t>,caret:Option<usize>,completion:&mut Option<VarCompletion>,errors:&mut Vec<DraftDiagnostic>,depth:usize,var_argument:bool){
    if depth>256{return}
    let mut first=var_argument;
    loop{
        let start=parser.position().byte_index();
        let Ok(token)=parser.next_including_whitespace_and_comments().cloned()else{break};
        let end=parser.position().byte_index();
        if matches!(token,Token::WhiteSpace(_)|Token::Comment(_)){
            if matches!(token,Token::Comment(_))&&!source[start..end].ends_with("*/"){
                errors.push(DraftDiagnostic{offset:start,message:"Unclosed CSS comment".into()});
            }
            continue;
        }
        if let Token::QuotedString(_)=&token{
            let raw=&source[start..end];
            let quote=raw.chars().next().unwrap_or_default();
            let escaped_end=raw.as_bytes().iter().rev().skip(1).take_while(|&&b|b==b'\\').count()%2==1;
            if raw.len()<2||!raw.ends_with(quote)||escaped_end{
                errors.push(DraftDiagnostic{offset:start,message:"Unclosed CSS string".into()});
            }
        }
        if first{
            first=false;
            if let Token::Ident(name)=&token
                && name.starts_with("--")
                && let Some(at)=caret.filter(|at|*at>=start+2&&*at<=end)
            {
                // Replace the whole identifier even when the caret is in its
                // middle. An existing ')' or ',' fallback is never duplicated.
                let mut tail=ParserInput::new(&source[end..]);
                let mut tail=Parser::new(&mut tail);
                let next=tail.next().ok();
                let append_close=!matches!(next,Some(Token::CloseParenthesis|Token::Comma));
                *completion=Some(VarCompletion{replace:start..end,query:source[start+2..at].to_owned(),append_close});
            }
        }
        use Token::*;
        let block=match &token{
            Function(name)=>Some((')',name.eq_ignore_ascii_case("var"))),
            ParenthesisBlock=>Some((')',false)),
            CurlyBracketBlock=>Some(('}',false)),
            SquareBracketBlock=>Some((']',false)),
            _=>None,
        };
        if let Some((close,is_var))=block{
            let mut inner_end=end;
            let _=parser.parse_nested_block(|nested|{
                walk_tokens(source,nested,caret,completion,errors,depth+1,is_var);
                inner_end=nested.position().byte_index();
                Ok::<_,cssparser::ParseError<'i,()>>(())
            });
            let outer_end=parser.position().byte_index();
            if inner_end==outer_end || !source[inner_end..outer_end].ends_with(close){
                errors.push(DraftDiagnostic{offset:start,message:format!("Missing '{close}'")});
            }
        }else if matches!(token,BadString(_)|BadUrl(_)|CloseParenthesis|CloseSquareBracket|CloseCurlyBracket){
            errors.push(DraftDiagnostic{offset:start,message:match token{
                BadString(_)=>"Unclosed CSS string".into(),BadUrl(_)=>"Invalid CSS URL".into(),_=>"Unexpected closing delimiter".into()
            }});
        }
    }
}

pub fn css_var_completion(css:&str,caret:usize)->Option<VarCompletion>{
    if !css.is_char_boundary(caret)||caret<2{return None}
    let(mut result,mut ignore)=(None,Vec::new());
    let mut input=ParserInput::new(css);
    walk_tokens(css,&mut Parser::new(&mut input),Some(caret),&mut result,&mut ignore,0,false);
    result
}
pub fn draft_css_analysis(css:&str)->CssDraftAnalysis{
    let mut result=CssDraftAnalysis::default();
    let warnings=Arc::new(RwLock::new(Vec::new()));
    let options=lightningcss::stylesheet::ParserOptions{warnings:Some(warnings.clone()),..stylesheet_parser_options()};
    let mut add=|error:&lightningcss::error::Error<lightningcss::error::ParserError<'_>>|{
        let message=error.kind.to_string();
        if let Some(loc)=&error.loc{
            result.diagnostics.push(diagnostic_at(css,loc.line,loc.column,message));
        }else{
            result.diagnostics.push(DraftDiagnostic{offset:0,message});
        }
    };
    match StyleSheet::parse(css,options){
        Ok(sheet)=>{
            let document=CssDocument::from_parsed_sheet(&sheet,css);
            for rule in document.rules{
                if rule.selectors.iter().any(|selector|selector.full_selector.eq_ignore_ascii_case(":root")||selector.full_selector.eq_ignore_ascii_case("html:root")){
                    for declaration in rule.declarations{
                        if declaration.property.starts_with("--"){
                            result.root_variables.insert(declaration.property,declaration.value);
                        }
                    }
                }
            }
        }
        Err(error)=>add(&error),
    }
    if let Ok(warnings)=warnings.read(){
        for error in warnings.iter(){add(error);}
    }
    let mut input=ParserInput::new(css);
    walk_tokens(css,&mut Parser::new(&mut input),None,&mut None,&mut result.diagnostics,0,false);
    normalize(&mut result.diagnostics);
    result
}

/// Use the same DOM sink, tree builder and tokenizer as PageCode. Feed actual
/// source chunks to associate emitted parser errors with the input boundary
/// where the authoritative parser detected them. No hand-maintained stack of
/// HTML tags: insertion modes, optional end tags, SVG & raw-text are HTML5.
pub fn draft_html_diagnostics(html:&str)->Vec<DraftDiagnostic>{
    use html5ever::{parse_document,ParseOpts,tendril::TendrilSink,tokenizer::TokenizerOpts,tree_builder::TreeBuilderOpts};
    let mut parser=parse_document(dom_query::Document::default(),ParseOpts{
        tokenizer:TokenizerOpts{exact_errors:true,..Default::default()},
        tree_builder:TreeBuilderOpts{scripting_enabled:false,exact_errors:true,..Default::default()},
    });
    let mut diagnostics=Vec::new();
    let mut last=0;
    let mut count=0;
    let mut record=|errors:&[std::borrow::Cow<'static,str>],offset:usize|{
        for error in &errors[count..]{
            // PageCode accepts body fragments and full documents. The HTML5
            // document parser recovers the omitted doctype in Initial mode.
            if error.contains("in insertion mode Initial"){continue;}
            let at=if offset<html.len()&&html.as_bytes()[offset]==b'>'{
                html[..offset].rfind('<').unwrap_or(offset)
            }else{offset};
            let message=if error.starts_with("Unexpected token "){
                // The exact parser includes an internal Debug token dump.
                // Keep the syntax report concise, with the actual source
                // tag at the diagnosed position where available.
                if offset<html.len()&&html.as_bytes()[offset]==b'>'&&offset>=at{
                    format!("Unexpected HTML tag {}",html[at..=offset].chars().take(60).collect::<String>())
                }else{"Unexpected HTML token".into()}
            }else{error.to_string()};
            diagnostics.push(DraftDiagnostic{offset:at,message});
        }
        count=errors.len();
    };
    for(at,ch)in html.char_indices(){
        if matches!(ch,'>'|'\n'){
            let end=at+ch.len_utf8();
            parser.process(html[last..end].into());
            last=end;
            record(&parser.tokenizer.sink.sink.errors.borrow(),at);
        }
    }
    if last<html.len(){
        parser.process(html[last..].into());
        record(&parser.tokenizer.sink.sink.errors.borrow(),html.len());
    }
    let document=parser.finish();
    record(&document.errors.borrow(),html.len());
    normalize(&mut diagnostics);
    diagnostics
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn html_uses_real_optional_raw_void_and_foreign_modes(){
        for html in ["<p>One<p>Two", "<ul><li>One<li>Two</ul>", "<img src=x><br><input><hr><meta name=x><link rel=x>",
            r#"<!doctype html><html><head><style>.x{content:'<div>'}</style></head><body><svg viewBox="0 0 10 10"><path d="M0 0"/></svg><script>if(1<2){console.log("</not-a-tag>")}</script><div data-d="x"></div></body></html>"#]{
            assert!(draft_html_diagnostics(html).is_empty(),"{html}: {:?}",draft_html_diagnostics(html));
        }
        for html in ["<main><div>broken", "<div><span></div>", "<main title=\"unterminated"]{
            assert!(!draft_html_diagnostics(html).is_empty(),"{html}");
        }
    }
    #[test]
    fn css_modern_rules_and_token_roots_share_cascade_parser(){
        let css=r#"@layer base { :root{--brand:red;} .a { color:red; & > .b:has(.x){color:blue} } }
        @container card (width > 300px){.foo{color:var(--brand)}} @scope (.card){.x{color:green}}
        @media (400px <= width < 900px){:root{--small:2px}}
        .literal{--noise:"}";background:url("a{b}.png");content:"var(--none)"}"#;
        let analysis=draft_css_analysis(css);
        assert!(analysis.diagnostics.is_empty(),"{:?}",analysis.diagnostics);
        assert_eq!(analysis.root_variables.get("--brand").map(String::as_str),Some("red"));
        assert!(analysis.root_variables.contains_key("--small"));
        assert!(!analysis.root_variables.contains_key("--noise"));
        for css in [".a{ color red; }", ".a {color:red", ".a {color:var(--broken;}", "/* unfinished"]{
            assert!(!draft_css_analysis(css).diagnostics.is_empty(),"{css}");
        }
    }
    #[test]
    fn diagnostic_positions_point_into_exact_source_without_misreading_valid_strings(){
        let html="<main>\n  <div><span>\n  </div>\n</main>";
        assert!(draft_html_diagnostics(html).iter().any(|d|html[d.offset..].starts_with("</div>")));
        assert!(draft_css_analysis(r#".x { content:"escaped \\";background:url("a)b}.png"); }"#).diagnostics.is_empty());
        assert!(draft_css_analysis(".x{content:\"missing").diagnostics.iter().any(|d|d.message.contains("string")));
        let css=".x{color:red}\r\n.y{ color red; }";
        assert!(draft_css_analysis(css).diagnostics.iter().any(|d|d.offset>css.find('\n').unwrap()));
    }
    #[test]
    fn completion_is_token_aware_and_replaces_full_identifier_without_extra_close(){
        for (css,query,expected,close) in [
            ("x{color:VAR(--bra|nd)}","bra","--brand",false),
            ("x{color:var(--|, #fff)}","","--",false),
            ("x{color:var( --bra|   )}","bra","--bra",false),
            ("x{color:var(--br|;}","br","--br",true),
            ("x{color:var(--foo,var(--b|))}","b","--b",false),
            ("x{content:'😀';color:var(--|)}","","--",false),
        ]{
            let caret=css.find('|').unwrap();let css=css.replace('|',"");let c=css_var_completion(&css,caret).expect(&css);
            assert_eq!(c.query,query);assert_eq!(&css[c.replace],expected);assert_eq!(c.append_close,close);
        }
        for css in ["/* var(--|) */", "x{content:'var(--|)'}","x{color:notvar(--|)}","x{color:var(--x, --|)}"]{
            let caret=css.find('|').unwrap();assert!(css_var_completion(&css.replace('|',""),caret).is_none(),"{css}");
        }
    }
}
