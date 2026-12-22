//! uwumedia.py: enlaces directos, páginas de imágenes y vistas previas.
use crate::{
    Cog,
    media::{self, Outcome, Person},
    s,
    video::Target,
    webhook::Sender,
};
use futures::future::join_all;
use regex::Regex;
use std::{
    collections::HashSet,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tagbot_ai::web::{Reader, host_of, preview_image};
use tagbot_app::{Refresh, services::TagHttp};
use tagbot_discord::{Bot, File};
use tagbot_net::{Download, FetchOptions, discord_media_key, request_refresh};
use tagbot_uwu::PROTECTED;
use tokio::{task::spawn_blocking, time::timeout};
use url::Url;

const IGNORED: &[&str] = &[
    "discord.com",
    "discord.gg",
    "youtube.com",
    "youtu.be",
    "tiktok.com",
    "instagram.com",
    "twitter.com",
    "x.com",
    "spotify.com",
    "twitch.tv",
];
const GIF: &[&str] = &["tenor.com", "klipy.com", "giphy.com"];
const PAGES: &[&str] = &[
    "imgur.com",
    "ibb.co",
    "imgbb.com",
    "postimg.cc",
    "postimages.org",
    "prnt.sc",
    "gyazo.com",
    "imgbox.com",
    "lightshot.com",
    "flickr.com",
    "freeimage.host",
    "iili.io",
];
const MAX_LINKS: usize = 5;
fn within(host: &str, sites: &[&str]) -> bool {
    sites.iter().any(|&site| {
        host.strip_suffix(site)
            .is_some_and(|prefix| prefix.is_empty() || prefix.ends_with('.'))
    })
}
fn hosted(host: &str) -> bool {
    within(host, PAGES) || within(host, GIF)
}
#[derive(Debug)]
pub struct Link<'a> {
    pub url: &'a str,
    pub start: usize,
    pub end: usize,
    pub label: &'a str,
    pub hidden: bool,
}
pub fn image_links(content: &str) -> Vec<Link<'_>> {
    let mut found = Vec::new();
    for m in PROTECTED.find_iter(content) {
        let (mut start, mut end, t) = (m.start(), m.end(), m.as_str());
        let (label, url) = if t.starts_with("](") {
            let Some(i) = content[..start].rfind('[') else {
                continue;
            };
            let label = &content[i + 1..start];
            start = i;
            (label, t[2..t.len() - 1].trim_matches(['<', '>']))
        } else {
            let url = t.trim_end_matches(['|', '*', '_', '~', ')']);
            end = start + url.len();
            ("", url)
        };
        if !url.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("http"))
            || within(&host_of(url), IGNORED)
        {
            continue;
        }
        let hidden = content[..start].ends_with("||") && content[end..].starts_with("||");
        found.push(Link {
            url,
            label,
            start,
            end,
            hidden,
        });
    }
    found
}
impl Cog {
    pub async fn download(&self, bot: &Bot, target: &str, limit: usize) -> Option<Download> {
        let options = FetchOptions {
            limit,
            ..Default::default()
        };
        let response = if let Some(http) = bot.try_state::<Arc<dyn TagHttp>>() {
            http.fetch(target, options).await
        } else {
            self.app.tag_http.fetch(target, options).await
        }
        .ok()?;
        (response.data.len() <= limit).then_some(response)
    }
    async fn get_shown(&self, bot: &Bot, url: &str) -> Option<(File, String)> {
        let mut target = url.to_owned();
        // Acotar también los ciclos og:image → otra página.
        for _ in 0..5 {
            let response = self.download(bot, &target, 25 * 1024 * 1024).await?;
            let kind = &response.content_type;
            if kind.starts_with("audio/")
                || kind.starts_with("video/")
                || media::is_picture(&response.data)
            {
                let url = Url::parse(&response.url).ok()?;
                let name = url
                    .path_segments()?
                    .next_back()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("archivo");
                let name = percent_encoding::percent_decode_str(name).decode_utf8_lossy();
                return Some((
                    media::data_file(&name, &response.data),
                    response.content_type,
                ));
            }
            if kind != "text/html" || !hosted(&host_of(&response.url)) {
                return None;
            }
            target = spawn_blocking(move || {
                let mut page = Reader::default();
                page.feed(&response.text());
                preview_image(&page).into_iter().next()
            })
            .await
            .ok()??;
        }
        None
    }
    async fn fetch_shown(
        &self,
        bot: &Bot,
        url: &str,
        sender: Option<&Sender<'_>>,
        asked: &mut bool,
        gif: &mut bool,
    ) -> Option<(File, String)> {
        if let Some(found) = self.get_shown(bot, url).await {
            return Some(found);
        }
        if discord_media_key(url).is_some()
            && let Ok(refreshed) = request_refresh(&Refresh(bot.rest()), &[url.to_owned()]).await
            && let Some(fresh) = refreshed.get(url)
            && let Some(found) = self.get_shown(bot, fresh).await
        {
            return Some(found);
        }
        let sender = sender?;
        *asked = true;
        for e in sender.preview(url).await {
            if e["url"] != url {
                continue;
            }
            let parts: &[&str] = match s(&e["type"]) {
                "gifv" | "video" => &["video"],
                "image" => &["thumbnail", "image"],
                _ => continue,
            };
            for &part in parts {
                for key in ["proxy_url", "url"] {
                    if let Some(address) = e[part][key].as_str()
                        && let Some(found) = self.get_shown(bot, address).await
                    {
                        *gif |= e["type"] == "gifv";
                        return Some(found);
                    }
                }
            }
        }
        None
    }
    async fn check_link(
        &self,
        bot: &Bot,
        url: &str,
        p: Person,
        limit: usize,
        sender: Option<&Sender<'_>>,
    ) -> Outcome {
        static SHOWN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\.(?:png|jpe?g|gif|webp|avif|mp4|webm|mov|mp3|ogg|wav|m4a|flac)$")
                .expect("patrón fijo")
        });
        let host = host_of(url);
        let mut asked = false;
        let mut gif = within(&host, GIF);
        let found = timeout(
            Duration::from_secs(12),
            self.fetch_shown(
                bot,
                url,
                sender.filter(|_| hosted(&host)),
                &mut asked,
                &mut gif,
            ),
        )
        .await
        .ok()
        .flatten();
        let Some((file, kind)) = found else {
            return if asked
                || within(&host, PAGES)
                || Url::parse(url).is_ok_and(|u| SHOWN.is_match(u.path()))
            {
                Outcome::Gone
            } else {
                Outcome::Same
            };
        };
        let outcome = if gif && kind.starts_with("video/") {
            let target = Target::Gif { keep: asked };
            self.media.clip(&self.app, &file, p, limit, target).await
        } else {
            self.media
                .file(&self.app, &file, &kind, p, limit, false)
                .await
        };
        match outcome {
            Outcome::Same if asked => Outcome::Posted,
            Outcome::Same if file.data.len() > limit => Outcome::Gone,
            Outcome::Same => media::as_upload(file, p.mode, false),
            o => o,
        }
    }
    pub async fn links(
        &self,
        bot: &Bot,
        content: &str,
        p: Person,
        limit: usize,
        sender: Option<&Sender<'_>>,
    ) -> (String, Vec<File>, Option<u64>) {
        let links = image_links(content);
        if links.is_empty() {
            return (content.into(), vec![], None);
        }
        let mut result = content.to_owned();
        let mut outcomes = join_all(
            links
                .iter()
                .take(MAX_LINKS)
                .map(|l| self.check_link(bot, l.url, p, limit, sender)),
        )
        .await;
        outcomes.resize_with(links.len(), || Outcome::Gone);
        let (mut kept, mut hidden) = (HashSet::new(), HashSet::new());
        let mut end_limit = content.len();
        for (l, o) in links.iter().zip(&mut outcomes).rev() {
            let (mut start, mut end) = (l.start, l.end);
            if l.hidden {
                hidden.insert(l.url.to_owned());
            }
            let new = match o {
                Outcome::Same => continue,
                Outcome::Text(t) => format!("{} {t}", l.label).trim().to_owned(),
                Outcome::File(f) => {
                    if l.hidden {
                        if !f.filename.starts_with("SPOILER_") {
                            f.filename.insert_str(0, "SPOILER_")
                        }
                        start -= 2;
                        end += 2;
                    }
                    l.label.to_owned()
                }
                Outcome::Posted => {
                    kept.insert(l.url.to_owned());
                    l.label.to_owned()
                }
                Outcome::Gone => format!("{} <{}>", l.label, l.url).trim().to_owned(),
            };
            // Etiquetas anidadas pueden solaparse. No cortar por bytes ya reemplazados.
            if end <= end_limit {
                result.replace_range(start..end, &new);
                end_limit = start;
            }
        }
        let first = if let Some(sender) = sender {
            sender.finish(&kept, &hidden).await
        } else {
            None
        };
        let files = outcomes
            .into_iter()
            .filter_map(|o| {
                if let Outcome::File(f) = o {
                    Some(f)
                } else {
                    None
                }
            })
            .collect();
        (result.trim().into(), files, first)
    }
}
