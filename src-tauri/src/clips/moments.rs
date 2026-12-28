//! Acha os melhores momentos de uma live por chat, som, falas e "mais reproduzidos".
//! Escrito do zero; os pesos foram medidos contra o mapa de replays de uma live real.

use super::stats::{clip, first_max, median, moving_median, percentile, smooth};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::Read;

pub const SAMPLE_RATE: usize = 16000;
const BLOCK: usize = 800; // 50 ms
pub const PER_SECOND: usize = SAMPLE_RATE / BLOCK;
const MIN_SECONDS: usize = 60;
/// (chave da razao, chave do tipo, o que conta como essa reacao)
const REACTIONS: [(&str, &str, &str); 4] = [
    ("clipWhyLaugh", "laugh", r"(?i)k{3,}|(?:ha|he|hua|rs|ka|ks|ak|js|sk){3,}|\bsocorro+\b|\b(?:chorando|urrando|passando mal)\b|[😂🤣😹]|\blol\b|\blmao\b|kekw|lul|risad|w{4,}|ㅋ{2,}|草"),
    ("clipWhyShock", "shock", r"(?i)\b(?:mds|meu deus|caraca|caralho|nossa|oxe|eita|q isso|que isso|wtf|omg)\b|a{4,}|[😱😨😳🤯]"),
    ("clipWhyPlay", "play", r"(?i)\b(?:pog\w*|boa+|brabo|insano|absurdo|g[eê]nio|gg|mito|amassou)\b|[🔥👏]"),
    ("clipWhyAsk", "ask", r"(?i)\bclip[ae]?\b|\bcorte\b"),
];
const GREETING: &str = r"(?i)^\W*(?:oi+|ol[aá]|salve|boa (?:noite|tarde)|bom dia|cheguei|tchau|flw|falou|first|primeiro)\b";
const CAPTION_LAUGH: &str = r"(?i)\[(?:risad|riso|laugh|gargalh)";

pub struct Message {
    pub at: f64,
    pub author: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub start: f64,
    pub end: f64,
    pub peak: usize,
    pub score: u32,
    /// "laugh", "shock", "play", "ask" ou "reaction".
    pub kind: String,
    /// Mensagens para o editor traduzir.
    pub why: Vec<String>,
    pub speech: String,
}

pub struct Found {
    pub moments: Vec<Moment>,
    pub score: Vec<f64>,
    #[cfg(test)]
    pub chat_delay: usize,
}

/// Mensagens do chat gravado (uma linha JSON por acao, como o yt-dlp salva).
pub fn read_chat(lines: impl Iterator<Item = String>) -> Vec<Message> {
    lines.filter_map(|line| serde_json::from_str::<Value>(&line).ok()).flat_map(|line| messages_of(&line)).collect()
}

fn messages_of(line: &Value) -> Vec<Message> {
    let replay = &line["replayChatItemAction"];
    let at = match &replay["videoOffsetTimeMsec"] {
        Value::String(s) => s.parse::<f64>().unwrap_or(0.0),
        other => other.as_f64().unwrap_or(0.0),
    } / 1000.0;
    if at <= 0.0 {
        return Vec::new();
    }
    let empty = Vec::new();
    let actions = replay["actions"].as_array().unwrap_or(&empty);
    actions
        .iter()
        .filter_map(|a| a.pointer("/addChatItemAction/item/liveChatTextMessageRenderer"))
        .map(|m| {
            let mut text = String::new();
            for run in m.pointer("/message/runs").and_then(Value::as_array).unwrap_or(&empty) {
                let emoji = &run["emoji"];
                if emoji.is_null() {
                    text.push_str(run["text"].as_str().unwrap_or(""));
                } else if emoji["isCustomEmoji"].as_bool().unwrap_or(false) {
                    text.push_str(&format!(" {} ", emoji.pointer("/shortcuts/0").and_then(Value::as_str).unwrap_or("")));
                } else {
                    text.push_str(emoji["emojiId"].as_str().unwrap_or(""));
                }
            }
            Message { at, author: m["authorExternalChannelId"].as_str().unwrap_or("").to_string(), text: text.trim().to_string() }
        })
        .collect()
}

/// Palavras da legenda (json3) com o instante de cada uma, em ordem.
pub fn read_captions(json: &Value) -> Vec<(f64, String)> {
    let empty = Vec::new();
    let mut words = Vec::new();
    for event in json["events"].as_array().unwrap_or(&empty) {
        let start = event["tStartMs"].as_f64().unwrap_or(0.0);
        for part in event["segs"].as_array().unwrap_or(&empty) {
            let word = part["utf8"].as_str().unwrap_or("").trim();
            if !word.is_empty() {
                words.push(((start + part["tOffsetMs"].as_f64().unwrap_or(0.0)) / 1000.0, word.to_string()));
            }
        }
    }
    words.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    words
}

/// Volume (RMS) a cada 50 ms, lendo o som aos poucos: PCM mono de 16 bits a 16 kHz.
pub fn read_volume(mut pcm: impl Read) -> std::io::Result<Vec<f64>> {
    let mut out = Vec::new();
    let mut block = [0u8; BLOCK * 2];
    loop {
        let mut filled = 0;
        while filled < block.len() {
            match pcm.read(&mut block[filled..])? {
                0 => return Ok(out),
                n => filled += n,
            }
        }
        let sum: f64 = block.chunks_exact(2).map(|b| (i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0).powi(2)).sum();
        out.push((sum / BLOCK as f64).sqrt());
    }
}

/// Quanto o chat demora: palavras raras ditas na live que aparecem no chat logo depois.
/// O pico inclui digitar; quem so ri responde antes, por isso vale a subida, e nao o topo.
fn chat_delay(words: &[(f64, String)], messages: &[Message]) -> usize {
    const DEFAULT: usize = 6;
    let mut said: HashMap<String, Vec<f64>> = HashMap::new();
    for (t, word) in words {
        let word: String = word.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == '_').collect();
        if word.chars().count() >= 5 {
            said.entry(word).or_default().push(*t);
        }
    }
    let long = Regex::new(r"\w{5,}").expect("regex");
    let mut hits = vec![0.0; 120];
    for message in messages {
        let text = message.text.to_lowercase();
        for word in long.find_iter(&text).map(|m| m.as_str()).collect::<HashSet<_>>() {
            for u in said.get(word).filter(|ts| ts.len() <= 6).into_iter().flatten() {
                let delay = message.at - u;
                if (0.0..120.0).contains(&delay) {
                    hits[delay as usize] += 1.0;
                }
            }
        }
    }
    let hits = smooth(&hits, 7);
    let floor = median(&hits[70..114]);
    let top = hits[..70].iter().copied().fold(0.0, f64::max);
    if top < 2.0 * floor || top * 7.0 < 30.0 {
        return DEFAULT;
    }
    hits[..70].iter().position(|h| *h > floor + 0.7 * (top - floor)).unwrap_or(DEFAULT)
}

/// 0 no ritmo comum desta live, 1 no nivel dos 0,5% mais fortes.
fn normal(x: &[f64]) -> Vec<f64> {
    let (low, high) = (percentile(x, 50.0), percentile(x, 99.5));
    x.iter().map(|v| clip((v - low) / (high - low).max(1e-6), 0.0, 1.3)).collect()
}

/// Pessoas diferentes nos ultimos 8 s, nao mensagens: um so usuario repetindo nao vira momento.
fn people(per_second: &[HashSet<&str>]) -> Vec<f64> {
    (0..per_second.len()).map(|i| per_second[i.saturating_sub(7)..=i].iter().flatten().collect::<HashSet<_>>().len() as f64).collect()
}

fn zip(a: &[f64], b: &[f64], f: impl Fn(f64, f64) -> f64) -> Vec<f64> {
    a.iter().zip(b).map(|(a, b)| f(*a, *b)).collect()
}

fn highest(x: &[f64], from: usize, to: usize) -> f64 {
    let to = to.min(x.len());
    x[from.min(to)..to].iter().copied().fold(f64::MIN, f64::max)
}

/// `replays` sao os "mais reproduzidos": (inicio, fim, valor de 0 a 1).
pub fn find(volume: &[f64], words: &[(f64, String)], messages: &[Message], replays: &[(f64, f64, f64)], wanted: usize) -> Result<Found, String> {
    let n = volume.len() / PER_SECOND;
    if n < MIN_SECONDS {
        return Err("err.clipsShort".into());
    }
    // Microfone que corta nao vira "silencio total".
    let db: Vec<f64> = volume.iter().map(|v| (20.0 * v.max(1e-5).log10()).max(-40.0)).collect();
    let loud: Vec<f64> = db.chunks_exact(PER_SECOND).map(|s| percentile(s, 90.0)).collect();
    let peak = zip(&smooth(&loud, 3), &moving_median(&loud, 90, 5), |v, usual| v - usual.max(-26.0));
    let burst: Vec<f64> = (0..n)
        .map(|i| {
            let calm = if i > 0 { median(&loud[i.saturating_sub(6)..i]) } else { 0.0 };
            if calm < -30.0 { (loud[i] - calm - 12.0).max(0.0) } else { 0.0 }
        })
        .collect();
    let sound = normal(&smooth(&peak.iter().map(|v| v.max(0.0)).collect::<Vec<_>>(), 5));

    let rules: Vec<Regex> = REACTIONS.iter().map(|r| Regex::new(r.2).expect("regex")).collect();
    let greeting = Regex::new(GREETING).expect("regex");
    let mut authors: Vec<HashSet<&str>> = vec![HashSet::new(); n];
    let mut reacting = authors.clone();
    let mut count = vec![vec![0.0f64; n]; REACTIONS.len()];
    for m in messages {
        let second = m.at as usize;
        if second >= n || greeting.is_match(&m.text) {
            continue;
        }
        authors[second].insert(&m.author);
        for (k, rule) in rules.iter().enumerate() {
            if rule.is_match(&m.text) {
                count[k][second] += 1.0;
                reacting[second].insert(&m.author);
            }
        }
    }
    let (crowd, mut reaction) = (people(&authors), people(&reacting));
    // Chat respondendo a uma pergunta do streamer tambem dispara, mas sem riso nem espanto: vale menos.
    let share = zip(&smooth(&reaction, 9), &smooth(&crowd, 9), |r, c| r / c.max(1.0));
    reaction = zip(&reaction, &share, |r, s| r * clip(s / 0.35, 0.3, 1.0));
    let floor = median(&crowd).max(1.0);
    let rhythm: Vec<f64> = moving_median(&crowd, 180, 5).iter().map(|v| v.max(floor)).collect();
    let busy = zip(&crowd, &rhythm, |c, r| c / r);
    let delay = if messages.is_empty() { 0 } else { chat_delay(words, messages) };
    let mut chat = vec![0.0; n];
    if !messages.is_empty() {
        let strong = normal(&zip(&reaction, &rhythm, |a, r| a / r.sqrt()));
        let many = normal(&busy);
        for i in 0..n.saturating_sub(delay) {
            let j = i + delay;
            chat[i] = 0.8 * strong[j] + 0.2 * many[j] * (2.0 * reaction[j] / crowd[j].max(1.0)).min(1.0);
        }
    }

    let caption_laugh = Regex::new(CAPTION_LAUGH).expect("regex");
    let mut laugh = vec![0.0f64; n];
    for (t, word) in words {
        if caption_laugh.is_match(word) {
            for s in (*t as usize)..(*t as usize + 4).min(n) {
                laugh[s] = 1.0;
            }
        }
    }

    let mut heat = vec![f64::NAN; n];
    for (from, to, value) in replays {
        for h in heat.iter_mut().take(*to as usize + 1).skip(*from as usize) {
            *h = *value;
        }
    }
    let known: Vec<f64> = heat.iter().copied().filter(|v| !v.is_nan()).collect();

    // Havendo chat, ele manda: som alto sozinho costuma ser so o streamer falando mais forte.
    // Os dois sinais juntos valem mais do que um so muito forte.
    let sound_near = smooth(&sound, 7);
    let mixed: Vec<f64> = (0..n)
        .map(|i| {
            let base = if messages.is_empty() { 0.8 * sound[i] + 0.2 * laugh[i] } else { 0.7 * chat[i] + 0.2 * sound[i] + 0.1 * laugh[i] };
            base + 0.35 * chat[i].min(sound_near[i])
        })
        .collect();
    let mut score = smooth(&mixed, 7);
    if !known.is_empty() {
        let usual = median(&known);
        for (s, h) in score.iter_mut().zip(&heat) {
            let h = if h.is_nan() { usual } else { *h };
            *s *= clip(0.85 + 0.3 * h / (2.0 * usual).max(1e-6), 0.85, 1.15);
        }
    }

    // Fora: tela de espera, cumprimentos e despedida. Em video curto a margem encolhe junto.
    let margin = n as f64 * 0.05;
    let first = talking_since(words) + 120f64.min(margin);
    let (from, to) = ((first as usize).min(n), n - 180f64.min(margin) as usize);
    let mut free: Vec<f64> = (0..n).map(|i| if (from..to).contains(&i) { score[i] } else { -1.0 }).collect();
    let mut peaks = Vec::new();
    while peaks.len() < wanted {
        let i = first_max(&free);
        if free[i] <= 0.0 {
            break;
        }
        peaks.push(i);
        free[i.saturating_sub(45)..(i + 46).min(n)].fill(-1.0);
    }
    let Some(&best) = peaks.first() else { return Err("err.clipsNone".into()) };

    let quiet = percentile(&db, 25.0);
    // Melhor ponto de corte entre a e b: pausa real, de preferencia perto do alvo.
    let cut = |a: f64, b: f64, target: f64| {
        let a = (a.max(0.0) * PER_SECOND as f64) as usize;
        let b = (b.min(n as f64 - 1.0).max(0.0) * PER_SECOND as f64) as usize;
        if b <= a {
            return target;
        }
        let mut chosen = (f64::MAX, a);
        for (i, level) in smooth(&db[a..b], 7).iter().enumerate() {
            let cost = (level - quiet).max(0.0) / 6.0 + ((a + i) as f64 / PER_SECOND as f64 - target).abs() / 12.0;
            if cost < chosen.0 {
                chosen = (cost, a + i);
            }
        }
        chosen.1 as f64 / PER_SECOND as f64
    };
    let hot = percentile(&known, 75.0);
    let moments = peaks
        .iter()
        .map(|&i| {
            // Onde a reacao comeca e onde morre.
            let strong = score[i] * 0.45;
            let (mut a, mut b) = (i, i);
            while a > 0 && i - a < 15 && score[a - 1] > strong {
                a -= 1;
            }
            while b < n - 1 && b - i < 20 && score[b + 1] > strong {
                b += 1;
            }
            let (af, bf) = (a as f64, b as f64);
            let start = cut(af - 28.0, af - 12.0, (af - 18.0).max(0.0));
            let end = clip(cut((bf + 1.0).max(start + 20.0), bf + 8.0, bf + 3.0), start + 20.0, start + 60.0).min(n as f64);
            let (chat_from, near) = ((i + delay).saturating_sub(5), i.saturating_sub(6));
            let counts: Vec<f64> = count.iter().map(|c| c[chat_from.min(n)..(i + delay + 11).min(n)].iter().sum()).collect();
            let top = first_max(&counts);
            let mut why = Vec::new();
            let key = |key: &str, value: String| crate::i18n::code(key, &[&value]);
            if highest(&chat, near, i + 7) > 0.45 {
                why.push(key("clipWhyChat", format!("{:.1}", highest(&busy, chat_from.min(n - 1), i + delay + 8))));
            }
            if counts[top] >= 3.0 {
                why.push(key(REACTIONS[top].0, format!("{:.0}", counts[top])));
            }
            if highest(&peak, near, i + 7) > 6.0 {
                why.push(key("clipWhyLoud", format!("{:.0}", highest(&peak, near, i + 7))));
            }
            if highest(&burst, near, i + 7) > 6.0 {
                why.push("clipWhyBurst".into());
            }
            if highest(&laugh, near, i + 7) > 0.0 {
                why.push("clipWhyCaption".into());
            }
            if heat[i] > hot {
                why.push("clipWhyReplay".into());
            }
            if why.is_empty() {
                why.push("clipWhyMild".into());
            }
            let speech: Vec<&str> = words.iter().filter(|w| start <= w.0 && w.0 < end).map(|w| w.1.as_str()).collect();
            Moment {
                start: hundredths(start),
                end: hundredths(end),
                peak: i,
                score: (100.0 * (score[i] / score[best]).min(1.0)).round() as u32,
                kind: if counts[top] >= 3.0 { REACTIONS[top].1 } else { "reaction" }.into(),
                why,
                speech: speech.join(" "),
            }
        })
        .collect();
    Ok(Found {
        moments,
        score,
        #[cfg(test)]
        chat_delay: delay,
    })
}

fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Primeiro instante com mais de 60 palavras no minuto seguinte; 0 sem legenda.
fn talking_since(words: &[(f64, String)]) -> f64 {
    let mut end = 0;
    for (i, (t, _)) in words.iter().enumerate() {
        while end < words.len() && words[end].0 < t + 60.0 {
            end += 1;
        }
        if end - i > 60 {
            return *t;
        }
    }
    0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(at: f64, author: usize, text: &str) -> Message {
        Message { at, author: format!("u{author}"), text: text.into() }
    }

    /// 20 minutos de fala baixa com uma explosao aos 600 s.
    fn volume() -> Vec<f64> {
        (0..1200 * PER_SECOND).map(|i| if (600 * PER_SECOND..606 * PER_SECOND).contains(&i) { 0.4 } else { 0.03 + 0.01 * ((i / 7) % 3) as f64 }).collect()
    }

    #[test]
    fn acha_a_explosao_do_chat_com_o_som_junto() {
        let mut chat: Vec<Message> = (0..1190).map(|i| message(i as f64 + 0.5, i % 9, "sim")).collect();
        chat.extend((0..30).map(|i| message(607.0 + i as f64 / 6.0, 100 + i, "kkkkkk")));
        let found = find(&volume(), &[], &chat, &[], 5).unwrap();
        let top = &found.moments[0];
        assert!((594..=612).contains(&top.peak), "{}", top.peak);
        assert_eq!((top.kind.as_str(), top.score), ("laugh", 100));
        assert!(top.start < 600.0 && top.end > 604.0 && (20.0..=60.0).contains(&(top.end - top.start)));
        assert!(top.why.contains(&crate::i18n::code("clipWhyLaugh", &["30"])), "{:?}", top.why);
    }

    #[test]
    fn sem_chat_e_sem_legenda_o_som_decide() {
        let found = find(&volume(), &[], &[], &[], 5).unwrap();
        assert!((596..=608).contains(&found.moments[0].peak));
        assert_eq!(found.moments[0].kind, "reaction");
    }

    #[test]
    fn video_curto_ou_sem_nada_devolve_mensagem() {
        assert_eq!(find(&vec![0.1; 30 * PER_SECOND], &[], &[], &[], 5).err().unwrap(), "err.clipsShort");
        assert_eq!(find(&vec![0.0; 600 * PER_SECOND], &[], &[], &[], 5).err().unwrap(), "err.clipsNone");
    }

    #[test]
    fn le_chat_com_emoji_e_ignora_linha_estranha() {
        let line = r#"{"replayChatItemAction":{"videoOffsetTimeMsec":"2500","actions":[{"addChatItemAction":{"item":{"liveChatTextMessageRenderer":{"authorExternalChannelId":"u1","message":{"runs":[{"text":"boa "},{"emoji":{"emojiId":"😂"}},{"emoji":{"emojiId":"x/y","isCustomEmoji":true,"shortcuts":[":kekw:"]}}]}}}}}]}}"#;
        let read = read_chat([line.to_string(), "lixo".into(), "{}".into()].into_iter());
        assert_eq!(read.len(), 1);
        assert_eq!((read[0].at, read[0].text.as_str()), (2.5, "boa 😂 :kekw:"));
    }
}
