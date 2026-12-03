use crate::{look, preview, watermark};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub platform: &'static str,
    pub placement: &'static str,
    pub width: u32,
    pub height: u32,
    pub max_edge: u32,
    pub max_bytes: usize,
    pub quality: i32,
    pub note: &'static str,
    pub source: &'static str,
}

const FACEBOOK: &str = "https://developers.facebook.com/docs/graph-api/reference/page/photos/";
const INSTAGRAM: &str = "https://developers.facebook.com/documentation/instagram-platform/instagram-graph-api/reference/ig-user/media";
const X: &str = "https://help.x.com/en/using-x/posting-gifs-and-pictures";

const fn preset(
    id: &'static str, platform: &'static str, placement: &'static str,
    (width, height): (u32, u32), max_edge: u32, mb: usize, note: &'static str, source: &'static str,
) -> Preset {
    Preset { id, platform, placement, width, height, max_edge, max_bytes: mb * 1_000_000, quality: 90, note, source }
}

pub const PRESETS: &[Preset] = &[
    preset("facebook-feed", "Facebook", "Bildinlägg", (0, 0), 2048, 10,
        "Urval bevarar bildförhållandet. 10 MB är gränsen för sidfoton via Meta API.", FACEBOOK),
    preset("facebook-feed-ad", "Facebook", "Flöde (annons)", (1440, 1800), 0, 30,
        "Meta rekommenderar 4:5 för denna annonsplacering.", "https://business.facebook.com/business/ads-guide/update/image/facebook-feed/outcome-engagement/post"),
    preset("instagram-portrait", "Instagram", "Flöde, stående", (1080, 1350), 0, 8,
        "4:5 för bildinlägg. Filgränsen gäller Meta API.", INSTAGRAM),
    preset("instagram-photo-app", "Instagram", "Flöde, 3:4 (appen)", (1080, 1440), 0, 0,
        "3:4 för publicering i Instagram-appen. Meta API använder andra proportioner.", "https://www.instagram.com/channel/AbblUjTFQ69pvy6a/AbZvyCPrUB0795Wn/"),
    preset("instagram-square", "Instagram", "Flöde, kvadratiskt", (1080, 1080), 0, 8,
        "1:1 för bildinlägg. Filgränsen gäller Meta API.", INSTAGRAM),
    preset("instagram-landscape", "Instagram", "Flöde, liggande", (1080, 566), 0, 8,
        "Liggande, nära 1,91:1. Filgränsen gäller Meta API.", INSTAGRAM),
    preset("instagram-story", "Instagram", "Story", (1080, 1920), 0, 8,
        "Meta rekommenderar 9:16 för Stories via API.", INSTAGRAM),
    preset("instagram-reels-cover", "Instagram", "Reels-omslag", (1080, 1920), 0, 8,
        "Meta rekommenderar 9:16 för omslaget. Flödesvyn kan visa ett kvadratiskt utsnitt.", INSTAGRAM),
    preset("x-wide", "X", "Bildinlägg, liggande", (1600, 900), 0, 5,
        "16:9 ryms inom X:s intervall för visning av en hel bild. Upp till fyra bilder per inlägg.", X),
    preset("x-square", "X", "Bildinlägg, kvadratiskt", (1200, 1200), 0, 5,
        "1:1 ryms inom X:s intervall för visning av en hel bild. Upp till fyra bilder per inlägg.", X),
    preset("x-tall", "X", "Bildinlägg, stående", (1080, 1440), 0, 5,
        "3:4 ryms inom X:s intervall för visning av en hel bild. Upp till fyra bilder per inlägg.", X),
    preset("bluesky", "Bluesky", "Bildinlägg", (0, 0), 2048, 2,
        "Upp till fyra bilder per inlägg. Urval bevarar bildförhållandet.", "https://docs.bsky.app/docs/tutorials/creating-a-post"),
    preset("discord", "Discord", "Bildbilaga", (0, 0), 2048, 20,
        "Urval bevarar bildförhållandet. Filgränsen gäller vanliga bilagor.", "https://support.discord.com/hc/en-us/articles/25444343291031-File-Attachments-FAQ"),
    preset("flickr", "Flickr", "Foto", (0, 0), 0, 200,
        "Urval behåller upplösningen. Flickr tillåter bilder upp till 31,25 gånger så breda som höga.", "https://www.flickrhelp.com/hc/en-us/articles/4404079649300-Flickr-upload-requirements"),
    preset("linkedin", "LinkedIn", "Bildinlägg, stående", (1080, 1350), 0, 5,
        "LinkedIn rekommenderar 1080 px bredd. Upp till 20 bilder per inlägg.", "https://www.linkedin.com/help/linkedin/answer/a527229/share-photos-on-linkedin"),
    preset("mastodon", "Mastodon", "Bildinlägg", (0, 0), 2880, 16,
        "Urval håller bilden under 8,3 megapixlar. Filgränsen kan variera mellan servrar.", "https://docs.joinmastodon.org/user/posting/"),
    preset("pinterest", "Pinterest", "Bildpin", (1000, 1500), 0, 20,
        "Pinterest rekommenderar 2:3. Filgränsen gäller webben.", "https://help.pinterest.com/en/article/review-pin-specs"),
    preset("reddit", "Reddit", "Bildinlägg (API)", (0, 0), 2048, 20,
        "Urval bevarar bildförhållandet. Filgränsen kommer från Reddits API.", "https://developers.reddit.com/docs/capabilities/server/media-uploads"),
    preset("snapchat-ad", "Snapchat", "Bildannons", (1080, 1920), 0, 5,
        "9:16 enligt Snapchats specifikation för bildannonser.", "https://businesshelp.snapchat.com/s/article/top-snap-specs?language=en_US"),
    preset("threads", "Threads", "Bildinlägg, stående", (1080, 1350), 0, 8,
        "Urvals 4:5-val ryms inom Threads API:s gränser för bildbredd och proportioner.", "https://developers.facebook.com/documentation/threads/posts#media-specifications"),
    preset("tiktok", "TikTok", "Fotoinlägg (API)", (0, 0), 1080, 20,
        "TikToks API-guide anger högst 1080p. Urval använder 1080 px på långsidan och bevarar proportionerna.", "https://developers.tiktok.com/docs/en/content-posting-api-media-transfer-guide#image-restrictions"),
    preset("tumblr", "Tumblr", "Bildinlägg", (0, 0), 4096, 20,
        "Urval bevarar proportionerna och håller bilden under Tumblrs pixelgränser.", "https://help.tumblr.com/knowledge-base/image-gif-troubleshooting/"),
    preset("whatsapp-status", "WhatsApp", "Status", (0, 0), 2048, 0,
        "WhatsApp rekommenderar en bild med hög kvalitet för Status. Urval bevarar proportionerna.", "https://faq.whatsapp.com/643144237275579/"),
    preset("youtube-community", "YouTube", "Community-inlägg", (1080, 1080), 0, 16,
        "YouTube rekommenderar 1:1. Upp till tio bilder per inlägg.", "https://support.google.com/youtube/answer/7124474"),
];

impl Preset {
    pub fn encode(
        &self, jpeg: &[u8], orientation: u8, stamp: Option<&(watermark::Watermark, watermark::Logo)>,
    ) -> Result<(Vec<u8>, bool), String> {
        let (mut rgb, mut w, mut h) = preview::decode_social_rgb(jpeg, orientation)?;
        let (tw, th) = if self.width > 0 {
            let (tw, th) = (self.width, self.height);
            let (cw, ch) = if u64::from(w) * u64::from(th) > u64::from(h) * u64::from(tw) {
                ((u64::from(h) * u64::from(tw) / u64::from(th)).max(1) as u32, h)
            } else {
                (w, (u64::from(w) * u64::from(th) / u64::from(tw)).max(1) as u32)
            };
            if (cw, ch) != (w, h) {
                let (skip, row, stride) = (((w - cw) / 2 * 3) as usize, (cw * 3) as usize, (w * 3) as usize);
                let top = ((h - ch) / 2) as usize;
                for y in 0..ch as usize {
                    let start = (top + y) * stride + skip;
                    rgb.copy_within(start..start + row, y * row);
                }
                rgb.truncate(row * ch as usize);
                (w, h) = (cw, ch);
            }
            (tw, th)
        } else if self.max_edge > 0 && w.max(h) > self.max_edge {
            let edge = u64::from(w.max(h));
            let fit = |n| (u64::from(n) * u64::from(self.max_edge) / edge).max(1) as u32;
            (fit(w), fit(h))
        } else {
            (w, h)
        };
        let enlarged = tw > w || th > h;
        if self.id == "flickr" && u64::from(tw) * 4 > u64::from(th) * 125 {
            return Err("Flickr tillåter inte bilder som är mer än 31,25 gånger så breda som höga".into());
        }
        if enlarged {
            rgb = preview::resize_social_rgb(&rgb, w, h, tw, th)?;
        } else if (w, h) != (tw, th) {
            rgb = look::downscale(&rgb, w, h, tw, th);
        }
        if let Some((wm, logo)) = stamp {
            watermark::stamp(&mut rgb, tw, th, wm, logo);
        }
        for quality in (1..=self.quality).rev().step_by(5).chain(std::iter::once(1)) {
            let bytes = preview::encode_rgb(&rgb, tw, th, quality)?;
            if self.max_bytes == 0 || bytes.len() <= self.max_bytes {
                return Ok((bytes, enlarged));
            }
        }
        Err(format!("bilden ryms inte inom {} MB för {}", self.max_bytes / 1_000_000, self.platform))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_about_the_center_and_enforces_a_byte_limit() {
        let mut seed = 7u32;
        let rgb: Vec<_> = (0..160 * 80 * 3).map(|i| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            if (40..120).contains(&(i / 3 % 160)) { (seed >> 24) as u8 } else { 0 }
        }).collect();
        let jpeg = preview::encode_rgb(&rgb, 160, 80, 95).unwrap();
        let mut preset = PRESETS.iter().find(|p| p.id == "instagram-square").copied().unwrap();
        (preset.width, preset.height, preset.max_bytes) = (80, 80, 2000);
        let (encoded, enlarged) = preset.encode(&jpeg, 1, None).unwrap();
        assert!(!enlarged && encoded.len() <= 2000);
        let (out, w, h) = preview::decode_rgb(&encoded).unwrap();
        assert_eq!((w, h), (80, 80));
        assert!(out[0..80 * 3].iter().map(|&p| u32::from(p)).sum::<u32>() / 240 > 90);
        preset.max_bytes = 1;
        assert!(preset.encode(&jpeg, 1, None).is_err());
    }
}
