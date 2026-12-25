//! Pinned official Lucide geometry and aliases, available offline.
//! The original ISC and Feather MIT notice accompanies every distribution.
use std::sync::OnceLock;

pub const LUCIDE_VERSION:&str="1.8.0";
pub const LUCIDE_LICENSE:&str=include_str!("../assets/lucide/LICENSE");
const DATA:&str=include_str!("../assets/lucide/icons.tsv");

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct LucideIcon{
    pub slug:&'static str,
    pub aliases:&'static str,
    pub body:&'static str,
}
impl LucideIcon{
    pub fn label(&self)->String{
        let mut name=self.slug.replace('-', " ");
        if let Some(first)=name.get_mut(..1){first.make_ascii_uppercase();}
        name
    }
    /// The unmodified nominal SVG for library previews.
    pub fn preview_svg(&self)->String{
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,self.body)
    }
}
pub fn lucide_icons()->&'static [LucideIcon]{
    static ICONS:OnceLock<Vec<LucideIcon>>=OnceLock::new();
    ICONS.get_or_init(||DATA.lines().map(|line|{
        let mut parts=line.splitn(3,'\t');
        LucideIcon{slug:parts.next().expect("vendored slug"),aliases:parts.next().expect("vendored aliases"),body:parts.next().expect("vendored geometry")}
    }).collect())
}
pub fn lucide_icon(slug:&str)->Option<&'static LucideIcon>{
    let entries=lucide_icons();
    entries.binary_search_by_key(&slug,|icon|icon.slug).ok().map(|i|&entries[i])
}
const COMMON:&[&str]=&["menu","search","x","check","arrow-left","arrow-right","arrow-up","arrow-down","star","user","home","heart","plus","minus","settings","bell","mail","calendar","download","upload","external-link","chevron-down","chevron-right","shopping-cart","image","camera","trash","edit","info","circle-help","lock","eye","share","link","map-pin","phone","play","pause","more-horizontal","more-vertical"];
fn extra_aliases(slug:&str)->&'static str{
    match slug{
        "menu"=>"hamburger|hamburger menu|navigation menu|nav",
        "x"=>"close|cancel|cross|dismiss",
        "check"=>"tick|done|check mark|confirm",
        "search"=>"magnifier|magnifying glass|find|lookup",
        "star"=>"favorite|favourite|rating",
        "user"=>"profile|account|person",
        "settings"=>"gear|cog|preferences",
        "trash"=>"delete|remove|bin",
        "heart"=>"like|love",
        "more-horizontal"=>"ellipsis|three dots",
        _=>"",
    }
}
fn normalized(raw:&str)->String{
    raw.to_lowercase().replace(['-','_']," ").split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn search_lucide_icons(query:&str)->Vec<&'static LucideIcon>{
    let query=normalized(query);
    let words=query.split_whitespace().collect::<Vec<_>>();
    let rank=|icon:&LucideIcon|{
        let name=icon.slug.replace('-', " ");
        let added=extra_aliases(icon.slug);
        let exact_alias=added.split('|').any(|alias|!alias.is_empty()&&alias==query);
        let official_alias=icon.aliases.split('|').any(|alias|alias==query);
        let all_words=words.iter().all(|word|name.contains(word)||icon.aliases.contains(word)||added.contains(word));
        if !all_words{return None;}
        Some(if query.is_empty(){3}else if exact_alias{0}else if name==query||official_alias{1}else if name.starts_with(&query){2}else{3})
    };
    let mut entries=lucide_icons().iter().filter_map(|icon|rank(icon).map(|score|(score,COMMON.iter().position(|slug|*slug==icon.slug).unwrap_or(usize::MAX),icon))).collect::<Vec<_>>();
    entries.sort_by_key(|(score,common,icon)|(*score,*common,icon.slug));
    entries.into_iter().map(|(_,_,icon)|icon).collect()
}
/// SVG copies (including exported website/standalone icons) carry the
/// applicable permissions, not just a runtime-library attribution link.
pub(crate) fn lucide_svg_notice()->&'static str{
    static NOTICE:OnceLock<String>=OnceLock::new();
    NOTICE.get_or_init(||{
        let isc=LUCIDE_LICENSE.split("\n---\n").next().unwrap_or(LUCIDE_LICENSE);
        let mit=LUCIDE_LICENSE.split_once("The MIT License (MIT)").map_or("",|(_,tail)|tail);
        format!("Lucide {LUCIDE_VERSION}, https://lucide.dev. ISC; Feather-derived icons MIT.\n{isc}\nThe MIT License (MIT){mit}").replace("--","- -")
    })
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn inventory_aliases_and_actual_svg_geometry_are_bundled(){
        assert_eq!(lucide_icons().len(),1695);
        for pair in lucide_icons().windows(2){assert!(pair[0].slug<pair[1].slug);}
        for (query,slug) in [("hamburger","menu"),("menu","menu"),("arrow right","arrow-right"),("arrow_right","arrow-right"),("check","check"),("close","x"),("search","search"),("star","star"),("user","user")]{
            assert_eq!(search_lucide_icons(query)[0].slug,slug, "{query}");
        }
        assert!(search_lucide_icons("nonexistent-sentinel-879").is_empty());
        assert!(lucide_icon("menu").unwrap().body.contains("M4 5h16"));
        assert!(lucide_svg_notice().contains("Copyright (c) 2026 Lucide"));
        assert!(lucide_svg_notice().contains("Copyright (c) 2013-present Cole Bemis"));
    }
}
