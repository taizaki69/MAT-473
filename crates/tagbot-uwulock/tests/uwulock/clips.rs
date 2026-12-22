//! test_uwulock.py: audio y vídeo sintéticos con ffmpeg local.
use super::{pictures::*, *};
use std::path::Path;
use tagbot_media::{FFMPEG, probe, run};
use tokio::fs;
async fn make(dir: &Path, args: &[&str], dest: &str) -> Vec<u8> {
    let mut cmd = vec![FFMPEG.clone(), "-v".into(), "error".into(), "-y".into()];
    cmd.extend(args.iter().map(|s| s.to_string()));
    cmd.push(dest.into());
    run(&cmd, 60, Some(dir)).await.unwrap();
    fs::read(dir.join(dest)).await.unwrap()
}
async fn pitch(dir: &Path, name: &str) -> f64 {
    let raw = make(
        dir,
        &["-i", name, "-ac", "1", "-ar", "48000", "-f", "s16le"],
        "result.raw",
    )
    .await;
    let n = raw.len() / 2;
    let samples = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|v| i16::from_le_bytes([v[0], v[1]]))
        .collect::<Vec<_>>();
    let mid = &samples[n / 4..3 * n / 4];
    let crossings = mid.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
    crossings as f64 * 24000. / mid.len() as f64
}
#[tokio::test]
async fn test_long_voice_notes_can_be_converted() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let data = make(
        dir,
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=200:duration=60",
            "-c:a",
            "libopus",
        ],
        "voz.ogg",
    )
    .await;
    let r = Rig::new().await;
    let note = r.attachment("voice-message.ogg", data, "audio/ogg");
    for (n, mode) in [(1, "uwu"), (2, "mock")] {
        r.mode(mode);
        let calls = r.attached(n, "", vec![note.clone()]).await;
        let dest = dir.join("voz.mp3");
        fs::write(&dest, &posts(&calls)[0].files[0].data)
            .await
            .unwrap();
        assert!((59.0..61.0).contains(&probe(&dest).await.unwrap().duration));
    }
}
#[tokio::test]
async fn test_voices_come_out_high_pitched() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let data = make(
        dir,
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=200:duration=3",
            "-c:a",
            "libopus",
        ],
        "voz.ogg",
    )
    .await;
    let r = Rig::new().await;
    let mut m = msg(1, "");
    m["attachments"] = json!([r.attachment("voice-message.ogg", data.clone(), "audio/ogg")]);
    m["flags"] = json!(8192);
    let calls = r.send(m).await;
    let file = &posts(&calls)[0].files[0];
    assert_eq!(file.filename, "nota-de-voz.mp3");
    let dest = dir.join("result.mp3");
    fs::write(&dest, &file.data).await.unwrap();
    assert!((2.8..3.2).contains(&probe(dest).await.unwrap().duration));
    assert!((290.0..330.0).contains(&pitch(dir, "result.mp3").await));
    let calls = r
        .attached(2, "", vec![r.attachment("hola rey.ogg", data, "audio/ogg")])
        .await;
    assert_eq!(posts(&calls)[0].files[0].filename, "howa_wey.mp3");
    let calls = r
        .attached(
            3,
            "",
            vec![r.attachment("voice-message.ogg", b"roto".to_vec(), "audio/ogg")],
        )
        .await;
    assert_eq!(body(&calls)["content"], REMOVED);
}
#[tokio::test]
async fn test_videos() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let data = make(
        dir,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=green:size=320x240:duration=1:rate=10",
            "-f",
            "lavfi",
            "-i",
            "sine=200:duration=1",
            "-pix_fmt",
            "yuv420p",
        ],
        "v.mp4",
    )
    .await;
    for answer in [NOTHING, CAPTION, WRITTEN, "mal"] {
        let (r, _) = reads(answer).await;
        let calls = r
            .attached(
                1,
                "",
                vec![r.attachment("v.mp4", data.clone(), "video/mp4")],
            )
            .await;
        let files = &posts(&calls)[0].files;
        if answer == WRITTEN {
            assert!(files.is_empty());
            assert_eq!(
                body(&calls)["content"],
                seal("Desuwulokeen bruh", "uwu", &[])
            );
            continue;
        }
        assert_eq!(files.len(), 1, "{answer} {:?}", body(&calls));
        let dest = dir.join("result.mp4");
        fs::write(&dest, &files[0].data).await.unwrap();
        let info = probe(dest).await.unwrap();
        assert_eq!(info.kind, "video");
        assert!((0.9..1.2).contains(&info.duration));
        assert!((280.0..340.0).contains(&pitch(dir, "result.mp4").await));
        let still = make(
            dir,
            &["-ss", "0.5", "-i", "result.mp4", "-frames:v", "1"],
            "still.png",
        )
        .await;
        assert_eq!(
            image::load_from_memory(&still)
                .unwrap()
                .into_luma8()
                .pixels()
                .any(|p| p[0] > 180),
            answer == CAPTION
        );
    }
}

#[tokio::test]
async fn test_gif_pickers_come_out_as_gifs() {
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path();
    let silent = |size: &'static str| {
        [
            "-f".to_owned(),
            "lavfi".into(),
            "-i".into(),
            format!("testsrc=size={size}:duration=1:rate=10"),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ]
    };
    let small = silent("320x240");
    let small = make(dir, &small.each_ref().map(String::as_str), "small.mp4").await;
    let large = silent("960x720");
    let large = make(dir, &large.each_ref().map(String::as_str), "large.mp4").await;
    let loud = make(
        dir,
        &[
            "-i",
            "small.mp4",
            "-f",
            "lavfi",
            "-i",
            "sine=200:duration=1",
        ],
        "loud.mp4",
    )
    .await;
    let page = "https://klipy.com/gifs/a";
    let proxy = "https://media.discordapp.net/a.mp4";
    let direct = "https://media.tenor.com/abc/a.mp4";
    for (answer, url, data, kind) in [
        (CAPTION, page, &small, "gif"),
        ("mal", page, &small, "gif"),
        (NOTHING, page, &large, "gif"),
        (CAPTION, page, &loud, "video"),
        // Sin mensaje de prueba no hay original que conservar: se sube.
        (NOTHING, direct, &small, "gif"),
        (CAPTION, direct, &small, "gif"),
    ] {
        let (r, _) = reads(answer).await;
        let source = if url == page { proxy } else { direct };
        r.web.put(source, data.clone(), "video/mp4");
        r.rest.reply(
            "webhooks/900/t/messages/10001?wait=true",
            Ok(json!({"embeds":[{"type":"gifv","url":url,"video":{"proxy_url":proxy}}]})),
        );
        let calls = r.send(msg(1, url)).await;
        let posts = posts(&calls);
        let file = posts
            .last()
            .and_then(|c| c.files.first())
            .unwrap_or_else(|| panic!("{answer} {url} {kind}: {:?}", body(&calls)));
        let ext = if kind == "gif" { ".gif" } else { ".mp4" };
        assert!(file.filename.ends_with(ext), "{answer} {}", file.filename);
        let dest = dir.join("result");
        fs::write(&dest, &file.data).await.unwrap();
        let info = probe(dest).await.unwrap();
        assert_eq!(info.kind, kind, "{answer} {url}");
        assert!((0.9..1.2).contains(&info.duration));
        assert!(info.width <= 640);
    }
}
