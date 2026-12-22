//! uwumedia.py: vídeos y notas de voz. ffmpeg se ejecuta mediante tagbot-media.
use crate::{
    media::{Outcome, Person, converted},
    ocr::{READ_FRAMES, Reader},
    paint::Painter,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tagbot_app::App;
use tagbot_discord::{Error, File, Result};
use tagbot_media::{self as media, Info, Plan, input_args, render};
use tokio::{fs, task::spawn_blocking};

#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Audio,
    Video,
    /// Tenor y Klipy sirven sus GIF como MP4 mudos: subidos tal cual salen con reproductor.
    /// `keep` indica que el mensaje de prueba puede quedarse si no hay nada que cambiar.
    Gif {
        keep: bool,
    },
}
fn voices(mode: &str) -> Vec<String> {
    let args: &[&str] = if mode == "mock" {
        &[
            "rubberband=pitch=1.1",
            "vibrato=f=4:d=0.9",
            "atrim=start=0.02",
            "asetpts=PTS-STARTPTS",
        ]
    } else {
        &["rubberband=pitch=1.55"]
    };
    args.iter().map(|s| s.to_string()).collect()
}
async fn ffmpeg(info: &Info, seek: Option<f64>, args: &[&str], path: &Path) -> Result {
    let mut cmd = vec![
        media::FFMPEG.clone(),
        "-v".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
    ];
    if let Some(t) = seek {
        cmd.extend(["-ss".into(), format!("{t:.3}")]);
    }
    cmd.extend(input_args(info, &info.path));
    cmd.extend(args.iter().map(|s| s.to_string()));
    cmd.push(path.to_string_lossy().into_owned());
    media::run(&cmd, media::JOB_TIMEOUT, None).await?;
    Ok(())
}
async fn upload(path: PathBuf, name: String) -> Result<Outcome> {
    Ok(Outcome::File(File::new(
        name,
        fs::read(path).await.map_err(Error::internal)?,
    )))
}
pub async fn change(
    reader: &Reader,
    app: &App,
    file: &File,
    p: Person,
    limit: usize,
    target: Target,
) -> Result<Outcome> {
    let dir = spawn_blocking(tempfile::tempdir)
        .await?
        .map_err(Error::internal)?;
    let result = process(reader, app, file, p, limit, target, dir.path()).await;
    let _ = spawn_blocking(move || dir.close()).await;
    result
}
async fn process(
    reader: &Reader,
    app: &App,
    file: &File,
    p: Person,
    limit: usize,
    target: Target,
    work: &Path,
) -> Result<Outcome> {
    let source = work.join("original");
    fs::write(&source, file.data.clone())
        .await
        .map_err(Error::internal)?;
    let info = media::probe(&source).await?;
    if target == Target::Audio || info.kind == "audio" {
        let plan = Plan {
            audio: voices(p.mode),
            ..Default::default()
        };
        let path = render(&info, plan, work, limit as u64, Some("mp3"), "voz").await?;
        let name = if file.filename == "voice-message.ogg" {
            "nota-de-voz.mp3".into()
        } else {
            converted(&file.filename, p.mode, "audio", "mp3")
        };
        return upload(path, name).await;
    }
    if !info.duration.is_finite()
        || info.duration > media::MAX_DURATION
        || info.width == 0
        || info.height == 0
    {
        return Ok(Outcome::Gone);
    }
    let count = (info.duration.ceil() as usize).clamp(1, READ_FRAMES);
    let mut frames = Vec::new();
    for i in 0..count {
        let still = work.join(format!("leer-{i}.png"));
        let moment = info.duration * (i as f64 + 0.5) / count as f64;
        ffmpeg(
            &info,
            Some(moment),
            &[
                "-frames:v",
                "1",
                "-vf",
                "scale='min(1280,iw)':-2",
                "-update",
                "1",
            ],
            &still,
        )
        .await?;
        if fs::try_exists(&still).await.map_err(Error::internal)? {
            let im = spawn_blocking(move || image::open(still).map(|im| im.into_rgba8()))
                .await?
                .map_err(Error::internal)?;
            frames.push(Arc::new(im));
        }
    }
    let Some(first) = frames.first() else {
        return Ok(Outcome::Gone);
    };
    let (width, height) = first.dimensions();
    let reading = reader.read(app, &frames, p).await;
    let audio = if info.has_audio {
        voices(p.mode)
    } else {
        vec![]
    };
    let small = info.width.max(info.height) <= 640;
    // Los clips con sonido de esos sitios sí son vídeos.
    let gif = matches!(target, Target::Gif { .. }) && !info.has_audio;
    let name = converted(&file.filename, p.mode, "video", "mp4");
    let even = |v: f64| ((v / 2.).round_ties_even() as u32).max(1) * 2;
    let mut plan = Plan {
        audio,
        ..Default::default()
    };
    match reading {
        None => {
            let scale = (640. / info.width.max(info.height) as f64).min(1.);
            let (w, h) = (
                even(info.width as f64 * scale),
                even(info.height as f64 * scale),
            );
            plan.video = vec![
                "scale=14:-2:flags=area".into(),
                format!("scale={w}:{h}:flags=neighbor"),
            ];
        }
        Some(r) if r.message && r.written() => return Ok(Outcome::Text(r.text())),
        Some(r) if r.written() => {
            let scale = 640. / width.max(height) as f64;
            let (w, h) = if small {
                (width, height)
            } else {
                (even(width as f64 * scale), even(height as f64 * scale))
            };
            let n = frames.len();
            let folder = work.to_owned();
            plan.inputs = spawn_blocking(move || -> Result<Vec<PathBuf>> {
                let paint = Painter::new(r, p.mode);
                frames
                    .into_iter()
                    .enumerate()
                    .map(|(i, frame)| {
                        let im = if small {
                            Arc::unwrap_or_clone(frame)
                        } else {
                            image::imageops::resize(
                                &*frame,
                                w,
                                h,
                                image::imageops::FilterType::CatmullRom,
                            )
                        };
                        let dest = folder.join(format!("capa-{i}.png"));
                        paint.layer(im, i).save(&dest).map_err(Error::internal)?;
                        Ok(dest)
                    })
                    .collect()
            })
            .await??;
            let mut graph = format!("{{i}}scale={w}:{h}[b0]");
            for i in 0..n {
                let j = i + 1;
                let start = info.duration * i as f64 / n as f64;
                let end = info.duration * j as f64 / n as f64 + if j == n { 1. } else { 0. };
                graph.push_str(&format!(";[b{i}][{j}:v]overlay=0:0:shortest=1:enable='between(t,{start:.3},{end:.3})'[b{j}]"));
            }
            plan.graph = format!("{graph};[b{n}]null{{o}}");
        }
        Some(_) => {
            if small && plan.audio.is_empty() && (!gif || target == (Target::Gif { keep: true })) {
                return Ok(Outcome::Same);
            }
            if small
                && !gif
                && info.vcodec == "h264"
                && (file.data.len() as f64) < limit as f64 * 0.9
            {
                let dest = work.join("copia.mp4");
                ffmpeg(
                    &info,
                    None,
                    &[
                        "-map",
                        "0:v:0",
                        "-map",
                        "0:a:0",
                        "-c:v",
                        "copy",
                        "-af",
                        &plan.audio.join(","),
                        "-c:a",
                        "aac",
                        "-b:a",
                        "128k",
                        "-movflags",
                        "+faststart",
                        "-map_metadata",
                        "-1",
                    ],
                    &dest,
                )
                .await?;
                if fs::metadata(&dest).await.map_err(Error::internal)?.len() <= limit as u64 {
                    return upload(dest, name).await;
                }
            }
            if !small {
                plan.video
                    .push("scale=w='if(gt(iw,ih),640,-2)':h='if(gt(iw,ih),-2,640)'".into());
            }
        }
    }
    if gif {
        match render(&info, plan.clone(), work, limit as u64, Some("gif"), "gif").await {
            Ok(path) => {
                return upload(path, converted(&file.filename, p.mode, "gif", "gif")).await;
            }
            // Un GIF pesa mucho más que el MP4: si no cabe, mejor el vídeo que nada.
            Err(e) => tracing::info!("El GIF con uwulock se queda en vídeo: {e}"),
        }
    }
    let path = render(&info, plan, work, limit as u64, Some("mp4"), "video").await?;
    upload(path, name).await
}
