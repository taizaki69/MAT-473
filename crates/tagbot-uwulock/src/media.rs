//! uwumedia.py: conversión de archivos. Sólo se conserva el original tras verificarlo.
use crate::{
    ocr::{self, FRAME_SIDE, READ_SIDE, Reader},
    paint::{Painter, Pixelated},
    video::{self, Target},
};
use std::{path::Path, sync::Arc};
use tagbot_app::App;
use tagbot_discord::File;
use tagbot_imaging::uwuframe::{Paint, add_frame_with};
use tagbot_uwu::{seal, seal_short};
use tokio::{sync::Semaphore, task::spawn_blocking};

pub const REMOVED: &str = "-# archivo quitado";
#[derive(Clone, Copy)]
pub struct Person {
    pub guild: u64,
    pub user: u64,
    pub mode: &'static str,
}
pub enum Outcome {
    Same,
    File(File),
    Text(String),
    Gone,
    Posted,
}
pub struct Media {
    pub reader: Reader,
    slots: Semaphore,
}
impl Default for Media {
    fn default() -> Self {
        Self {
            reader: Reader::default(),
            slots: Semaphore::new(2),
        }
    }
}
pub fn rename(name: &str, mode: &str) -> String {
    let path = Path::new(name.strip_prefix("SPOILER_").unwrap_or(name));
    let stem = path
        .file_stem()
        .and_then(|v| v.to_str())
        .unwrap_or_default();
    let mut new = seal_short(&stem.replace('_', " "), mode).replace(' ', "_");
    if let Some(ext) = path.extension().and_then(|v| v.to_str()) {
        new.push('.');
        // Una extensión arbitraria también puede ser el mensaje. Conservar
        // solo las conocidas para los formatos que admitimos.
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp"
        ) || text_extension(ext)
        {
            new.push_str(ext)
        } else {
            new.push_str(&seal_short(ext, mode))
        }
    }
    // Un nombre de URL ya decodificado puede romper el multipart completo.
    if new.contains(['\r', '\n', '"', '\0']) {
        new = new.replace(['\r', '\n', '"', '\0'], "_");
    }
    new
}
pub fn converted(name: &str, mode: &str, default: &str, ext: &str) -> String {
    let renamed = rename(name, mode);
    let stem = Path::new(&renamed)
        .file_stem()
        .and_then(|v| v.to_str())
        .filter(|v| !v.is_empty())
        .unwrap_or(default);
    format!("{stem}.{ext}")
}
pub fn is_picture(data: &[u8]) -> bool {
    image::guess_format(data).is_ok()
}
fn text_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "txt"
            | "md"
            | "log"
            | "csv"
            | "json"
            | "xml"
            | "yml"
            | "yaml"
            | "ini"
            | "srt"
            | "py"
            | "js"
            | "ts"
            | "html"
            | "css"
            | "c"
            | "cpp"
            | "h"
            | "java"
            | "sh"
            | "sql"
            | "lua"
            | "rs"
    )
}
fn text_file(data: &[u8], name: &str, kind: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let written = kind.starts_with("text/") || text_extension(ext);
    written
        && data.len() <= 1_000_000
        && !data.starts_with(b"%PDF")
        && !data.starts_with(b"PK\x03\x04")
        && !data.starts_with(br"{\rtf")
        && !data.iter().any(|b| matches!(b,0..=8|14..=31))
}
impl Media {
    pub async fn file(
        &self,
        app: &App,
        file: &File,
        kind: &str,
        p: Person,
        limit: usize,
        frame: bool,
    ) -> Outcome {
        let name = &file.filename;
        let data = &file.data;
        if kind.starts_with("audio/") || kind.starts_with("video/") {
            let target = if kind.starts_with("audio/") {
                Target::Audio
            } else {
                Target::Video
            };
            return self.clip(app, file, p, limit, target).await;
        }
        if (kind.starts_with("image/") && !kind.contains("svg")) || is_picture(data) {
            return self
                .picture(app, file, p, limit, frame)
                .await
                .unwrap_or(Outcome::Gone);
        }
        let data = data.clone();
        let name = name.clone();
        let kind = kind.to_owned();
        spawn_blocking(move || {
            if !text_file(&data, &name, &kind) {
                return Outcome::Gone;
            }
            let text = std::str::from_utf8(data.strip_prefix(&[239, 187, 191]).unwrap_or(&data))
                .map(str::to_owned)
                .unwrap_or_else(|_| data.iter().copied().map(char::from).collect());
            Outcome::File(File::new(
                rename(&name, p.mode),
                seal(&text, p.mode, &[]).into_bytes(),
            ))
        })
        .await
        .unwrap_or(Outcome::Gone)
    }
    pub async fn clip(
        &self,
        app: &App,
        file: &File,
        p: Person,
        limit: usize,
        target: Target,
    ) -> Outcome {
        let Ok(_permit) = self.slots.acquire().await else {
            return Outcome::Gone;
        };
        video::change(&self.reader, app, file, p, limit, target)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!("No se pudo cambiar un vídeo o audio con uwulock: {e}");
                Outcome::Gone
            })
    }
    async fn picture(
        &self,
        app: &App,
        file: &File,
        p: Person,
        limit: usize,
        frame: bool,
    ) -> Option<Outcome> {
        let data = file.data.clone();
        let (frames, size) = {
            let _permit = self.slots.acquire().await.ok()?;
            spawn_blocking(move || ocr::frames_of(&data)).await.ok()??
        };
        let frame = frame && p.mode == "uwu";
        let fits = size
            <= if frames.len() == 1 {
                READ_SIDE
            } else {
                FRAME_SIDE
            };
        let reading = self.reader.read(app, &frames, p).await;
        drop(frames);
        // El códec sólo recorre todos los cuadros de estos formatos. TIFF y
        // otros contenedores pueden ocultar páginas que no se hayan leído.
        let safe = reading.as_ref().is_some_and(|r| !r.written())
            && fits
            && matches!(
                image::guess_format(&file.data),
                Ok(image::ImageFormat::Png
                    | image::ImageFormat::Jpeg
                    | image::ImageFormat::Gif
                    | image::ImageFormat::WebP)
            );
        if safe && !frame {
            return Some(Outcome::Same);
        }
        let data = file.data.clone();
        let name = file.filename.clone();
        let _permit = self.slots.acquire().await.ok()?;
        spawn_blocking(move || {
            let paint: Option<Box<dyn Paint>> = match reading {
                None => Some(Box::new(Pixelated)),
                Some(r) if r.message && r.written() => return Outcome::Text(r.text()),
                Some(r) if r.written() => Some(Box::new(Painter::new(r, p.mode))),
                _ => None,
            };
            match add_frame_with(&data, limit, paint.as_deref(), frame, READ_SIDE) {
                Some((out, ext)) => {
                    Outcome::File(File::new(converted(&name, p.mode, "imagen", ext), out))
                }
                None if safe => Outcome::Same,
                None => Outcome::Gone,
            }
        })
        .await
        .ok()
    }
}

pub fn as_upload(mut file: File, mode: &str, sticker: bool) -> Outcome {
    if !sticker {
        file.filename = rename(&file.filename, mode)
    }
    file.description = None;
    Outcome::File(file)
}

pub fn append(
    outcome: Outcome,
    mode: &str,
    spoiler: bool,
    description: Option<&str>,
    texts: &mut Vec<String>,
    files: &mut Vec<File>,
) {
    match outcome {
        Outcome::File(mut file) => {
            if spoiler {
                file = file.spoiler();
            }
            file.description = description
                .filter(|d| !d.is_empty())
                .map(|v| crate::text::short(v, mode, 1024));
            files.push(file);
        }
        Outcome::Text(t) => {
            let written = seal(&t, mode, &[]);
            texts.push(if spoiler {
                format!("||{written}||")
            } else {
                written
            });
        }
        Outcome::Gone | Outcome::Same => texts.push(REMOVED.into()),
        Outcome::Posted => {}
    }
}

// El sellado de texto puede aumentar el tamaño. Comprobar también los
// archivos conservados tras OCR y los que llegaron mediante enlaces.
pub fn fit_files(files: &mut Vec<File>, texts: &mut Vec<String>, limit: usize) {
    let mut room = tagbot_discord::MAX_UPLOAD_BYTES;
    let mut count = 0;
    files.retain(|f| {
        if count == 10 || f.data.len() > limit.min(room) {
            texts.push(REMOVED.into());
            return false;
        }
        room -= f.data.len();
        count += 1;
        true
    });
}

pub fn data_file(name: &str, data: &[u8]) -> File {
    File::new(name, Arc::<[u8]>::from(data))
}
