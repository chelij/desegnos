use super::*;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub(super) fn read_picture(path: &Path) -> anyhow::Result<(String, u32, u32)> {
    let bytes = read_file(path)?;
    let mime = if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("svg"))
    {
        "image/svg+xml"
    } else {
        image::guess_format(&bytes)?.to_mime_type()
    };
    let uri = desegnos_core::limits::image_data_uri(mime, &bytes);
    let (width, height) =
        Project::picture_dimensions(&uri).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok((uri, width, height))
}
fn read_file(path: &Path) -> anyhow::Result<Vec<u8>> {
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take(desegnos_core::limits::MAX_REQUEST_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= desegnos_core::limits::MAX_REQUEST_FILE_BYTES,
        "That file is too large."
    );
    Ok(bytes)
}
enum Dropped {
    Picture(String, u32, u32, String),
    Text(String),
}

impl AppView {
    pub(super) fn drop_files(
        &mut self,
        paths: Vec<PathBuf>,
        point: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() || self.web.is_some() {
            return;
        }
        let project = self.session.project().id;
        let location = (
            (f64::from(point.x) - self.camera[0]) / self.camera[2],
            (f64::from(point.y) - self.camera[1]) / self.camera[2],
        );
        cx.spawn(async move|app,cx|{
            let result=cx.background_executor().spawn(async move{
                let mut files=vec![];
                for path in paths.into_iter().take(32){
                    let bytes=read_file(&path)?;
                    if image::guess_format(&bytes).is_ok()||path.extension().is_some_and(|s|s.eq_ignore_ascii_case("svg")){
                        let(uri,w,h)=read_picture(&path)?;files.push(Dropped::Picture(uri,w,h,path.file_name().unwrap_or_default().to_string_lossy().into_owned()));
                    }else{let text=String::from_utf8(bytes)?;anyhow::ensure!(text.chars().count()<=desegnos_core::limits::MAX_PROMPT_CHARS,"That text is too long for a canvas note. Attach it as request context.");files.push(Dropped::Text(text));}
                }Ok::<_,anyhow::Error>(files)
            }).await;
            let _=app.update(cx,|s,cx|{if s.session.project().id!=project{return;}match result{Ok(files)=>{for(index,file)in files.into_iter().enumerate(){let location=(location.0+index as f64*24.,location.1+index as f64*24.);match file{Dropped::Picture(uri,w,h,name)=>s.place_picture_at(uri,w,h,&name,location,cx),Dropped::Text(text)=>{let id=Uuid::new_v4();s.execute(Command::AddReferenceItem{item:desegnos_core::ReferenceItem{id,rect:Rect{x:location.0,y:location.1,width:260.,height:160.},kind:desegnos_core::ReferenceKind::Note{text}},picture_data_uri:None},cx);}}}},Err(e)=>{s.error=Some(format!("Couldn't import those files: {e}"));cx.notify();}}});
        }).detach();
    }
    fn place_picture_at(
        &mut self,
        uri: String,
        width: u32,
        height: u32,
        name: &str,
        location: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let scale = (480. / width.max(1) as f64).min(1.);
        let mut rect = Rect {
            x: location.0,
            y: location.1,
            width: width.max(1) as f64 * scale,
            height: height.max(1) as f64 * scale,
        };
        if let Some((page, size)) = self.boundary_at(location.0, location.1) {
            rect.x -= size.x;
            rect.y -= size.y;
            let mut element = empty_element(ElementKind::Image, rect);
            element.name = Some(name.chars().take(120).collect());
            // A dropped picture follows the page it lands on and the colours picked in
            // Properties, as React's native drop applies them.
            let element = Self::for_background(element, self.session.project().page(page).ok());
            let element = self.with_picked_colours(element, None);
            let id = element.id;
            let index = self
                .session
                .project()
                .page(page)
                .map(|p| p.elements.len())
                .unwrap_or(0);
            self.execute(
                Command::InsertElements {
                    page_id: page,
                    parent_id: None,
                    index,
                    elements: vec![element],
                    picture_data_uri: Some(uri),
                    size_id: Some(size.id),
                },
                cx,
            );
            self.selected = Some((page, id, size.id));
            self.additional.clear();
            self.selected_items.clear();
        } else {
            let id = Uuid::new_v4();
            self.execute(
                Command::AddReferenceItem {
                    item: desegnos_core::ReferenceItem {
                        id,
                        rect,
                        kind: desegnos_core::ReferenceKind::Image {
                            picture: Uuid::nil(),
                            name: name.to_owned(),
                        },
                    },
                    picture_data_uri: Some(uri),
                },
                cx,
            );
            self.reference = Some(id);
            self.selected = None;
            self.additional.clear();
            self.selected_items.clear();
        }
    }
}
