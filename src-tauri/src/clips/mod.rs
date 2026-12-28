//! Clipes de uma live: acha os melhores momentos, baixa so esses trechos e gera os videos 9:16 aprovados.
//!
//! Cada live fica numa pasta propria (`<id do video>`), com `live.json`, `choices.json` e `sections/`.
//! Os clipes prontos vao para a pasta que o usuario escolher, nunca para ca.

mod face;
mod frame;
mod moments;
mod stats;
pub mod tools;

use crate::drive::Error;
use crate::i18n::code;
use crate::{youtube, Shared};
use frame::{Layout, Layouts, Plan, Scene};
use moments::Moment;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;

pub const WINDOW: &str = "clips";
const WANTED: usize = 12;
const MARGIN: f64 = 12.0; // sobra dos dois lados, para ajustar inicio e fim sem baixar de novo
const DOWNLOADS: usize = 3;
const RENDERS: usize = 2;
const QUALITY: u32 = 18;
/// So o som decide os momentos. Os formatos com imagem ficam para quando o YouTube nao oferece som separado.
/// Live com dublagem automatica: o som original vem primeiro, senao a escolha seria feita sobre a dublagem.
const SOUND: &str = "wa[language_preference>0]/139/249/250/140/251/18/w[language_preference>0][acodec!=none]/233/234/wa/91/92/93/w";
/// Segunda tentativa: numa mesma live o YouTube as vezes recusa um formato no meio e entrega outro inteiro.
const SOUND_AGAIN: &str = "w[language_preference>0][acodec!=none]/92/93/91/18/wa/w";
/// H.264 com som, de preferencia em um arquivo so (HLS), ate 1080p.
const PICTURE: &str = "301/96/299+140/137+140/bv*[height<=1080][vcodec^=avc1]+ba[acodec^=mp4a]/b[height<=1080]";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Clip {
    id: u32,
    #[serde(flatten)]
    moment: Moment,
    /// Instante da live em que o trecho baixado comeca, e a duracao dele. Zero enquanto nao baixou.
    #[serde(default)]
    base: f64,
    #[serde(default)]
    length: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Live {
    id: String,
    url: String,
    title: String,
    duration: f64,
    #[serde(default)]
    thumb: String,
    created: u64,
    #[serde(default)]
    ready: bool,
    #[serde(default)]
    has_chat: bool,
    /// Forca de cada parte da live, para a linha do tempo.
    curve: Vec<f64>,
    clips: Vec<Clip>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    start: f64,
    end: f64,
    /// "yes", "no" ou "".
    vote: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    layouts: Option<Layouts>,
    /// O enquadramento da versao 16:9, separado do 9:16.
    #[serde(skip_serializing_if = "Option::is_none")]
    wide: Option<Layouts>,
}

type Choices = BTreeMap<u32, Choice>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedLayout {
    name: String,
    layout: Layout,
    #[serde(default)]
    wide: bool,
}

/// Andamento de um trabalho, enviado ao painel e ao editor. `stage`: access, sound, moments, sections ou render.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Progress {
    job: &'static str,
    id: String,
    title: String,
    stage: &'static str,
    percent: Option<f64>,
    done: usize,
    total: usize,
    /// running, done, fail ou cancelled.
    state: &'static str,
    message: String,
}

/// Um trabalho de cada tipo por vez: achar momentos e gerar clipes nao travam um ao outro nem os downloads.
#[derive(Default)]
struct Slot {
    cancel: Mutex<Option<Arc<AtomicBool>>>,
    last: Mutex<Option<Progress>>,
}

#[derive(Default)]
pub struct Jobs {
    find: Slot,
    render: Slot,
    scenes: Mutex<HashMap<PathBuf, Arc<Vec<Scene>>>>,
    open: Mutex<String>,
    files: Mutex<()>,
}

impl Slot {
    fn start(&self) -> Result<Arc<AtomicBool>, String> {
        let mut current = self.cancel.lock().unwrap();
        if current.is_some() {
            return Err("err.clipsBusy".into());
        }
        let flag = Arc::new(AtomicBool::new(false));
        *current = Some(flag.clone());
        Ok(flag)
    }

    fn stop(&self) {
        if let Some(flag) = self.cancel.lock().unwrap().as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn tell(&self, app: &AppHandle, progress: Progress) {
        if progress.state != "running" {
            *self.cancel.lock().unwrap() = None;
        }
        let before = self.last.lock().unwrap().replace(progress.clone());
        // O yt-dlp avisa centenas de vezes por segundo: so passa o que muda na tela.
        let shown = |p: &Progress| (p.id.clone(), p.title.clone(), p.stage, p.state, p.done, p.total, p.percent.map(|v| v as i64));
        if progress.state == "running" && before.is_some_and(|b| shown(&b) == shown(&progress)) {
            return;
        }
        let _ = app.emit("clips", progress);
    }

    fn running(&self) -> Option<Progress> {
        self.last.lock().unwrap().clone().filter(|p| p.state == "running")
    }
}

// ---------------------------------------------------------------- arquivos

/// Grava num temporario e troca: um corte de energia nao deixa o arquivo pela metade.
fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, serde_json::to_vec(value)?)?;
    std::fs::rename(temp, path)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Dados grandes e que da para refazer: ficam fora da pasta de configuracoes que o Windows sincroniza.
fn root(app: &AppHandle) -> PathBuf {
    match std::env::var_os("FREY_PROJECT_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_local_data_dir().unwrap_or_default(),
    }
    .join("clipes")
}

fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Pasta da live; so aceita o id de um video, nunca um caminho.
fn live_dir(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    if valid_id(id) { Ok(root(app).join(id)) } else { Err("err.clipsGone".into()) }
}

fn load_live(app: &AppHandle, id: &str) -> Result<(PathBuf, Live), String> {
    let dir = live_dir(app, id)?;
    let live = read_json(&dir.join("live.json")).ok_or("err.clipsGone")?;
    Ok((dir, live))
}

fn section(dir: &Path, clip: u32, ext: &str) -> PathBuf {
    dir.join("sections").join(format!("{clip:02}.{ext}"))
}

fn video_id(url: &str) -> Option<String> {
    let host = Regex::new(r"(?i)^(?:https?://)?(?:[\w-]+\.)*(?:youtube\.com|youtu\.be)/").expect("regex");
    let id = Regex::new(r"(?:[?&]v=|youtu\.be/|/live/|/shorts/|/embed/)([\w-]{11})(?:[^\w-]|$)").expect("regex");
    let url = url.trim();
    host.is_match(url).then(|| id.captures(url).map(|c| c[1].to_string())).flatten()
}

fn folder_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries.filter_map(Result::ok).map(|e| if e.path().is_dir() { folder_size(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) }).sum()
}

// ---------------------------------------------------------------- achar os momentos

fn text(e: std::io::Error) -> Error {
    Error::from(e)
}

fn yt_error(error: Error) -> Error {
    match error {
        Error::Message(text) if !text.starts_with("err.") => Error::Message(youtube::friendly_error(&text)),
        other => other,
    }
}

fn yt_dlp(access: &[String], args: &[&str], url: &str) -> Result<std::process::Command, Error> {
    let mut command = tools::tool("yt-dlp")?;
    command.args(["--ignore-config", "--no-warnings", "--no-playlist", "--encoding", "utf-8", "--socket-timeout", "20"]);
    command.args(access).args(args).args(["--", url]);
    Ok(command)
}

struct Source {
    volume: Vec<f64>,
    words: Vec<(f64, String)>,
    messages: Vec<moments::Message>,
}

/// Som, chat e legenda ao mesmo tempo. So o som e obrigatorio: nem toda live tem chat gravado ou legenda.
fn fetch_source(raw: &Path, url: &str, info: &Value, access: &[String], cancel: &AtomicBool, on_percent: &(dyn Fn(f64) + Sync)) -> Result<Source, Error> {
    std::fs::create_dir_all(raw).map_err(text)?;
    let path = |name: &str| raw.join(name).display().to_string();
    let has_chat = info.pointer("/subtitles/live_chat").is_some();
    let caption = caption_language(info);
    let quiet = |args: &[&str]| -> Result<(), Error> { tools::run(&mut yt_dlp(access, args, url)?, cancel, tools::read_all).map(|_| ()) };
    std::thread::scope(|scope| {
        let chat = scope.spawn(|| has_chat.then(|| quiet(&["-q", "--skip-download", "--write-subs", "--sub-langs", "live_chat", "-o", &path("chat")])));
        let words = scope.spawn(|| {
            caption.as_ref().map(|lang| quiet(&["-q", "--skip-download", "--write-subs", "--write-auto-subs", "--sub-langs", lang, "--sub-format", "json3", "-o", &path("cap")]))
        });
        let listen = |format: &str, name: &str| -> Result<Vec<f64>, Error> {
            let template = "download:FREYPROG|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|NA|NA|x";
            let target = path(&format!("{name}.%(ext)s"));
            let args = ["-f", format, "-N", "8", "--abort-on-unavailable-fragments", "--newline", "--no-simulate", "--progress", "--progress-template", template, "--print", "after_move:FREYDONE|%(filepath)s", "-o", &target];
            let mut file = None;
            let read = |out| {
                for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
                    let line = String::from_utf8_lossy(&line).trim().to_string();
                    if let Some(done) = line.strip_prefix("FREYDONE|") {
                        file = Some(PathBuf::from(done));
                    } else if let Some(p) = youtube::parse_progress(&line) {
                        if let Some(total) = p.total.filter(|t| *t > 0) {
                            on_percent((p.done as f64 * 100.0 / total as f64).min(100.0));
                        }
                    }
                }
            };
            tools::run(&mut yt_dlp(access, &args, url)?, cancel, read).map_err(yt_error)?;
            let file = file.ok_or_else(|| Error::Message("err.ytNoFile".into()))?;
            let mut ffmpeg = tools::tool("ffmpeg")?;
            ffmpeg.args(["-nostdin", "-v", "error", "-i"]).arg(&file).args(["-vn", "-ac", "1", "-ar", &moments::SAMPLE_RATE.to_string(), "-f", "s16le", "-"]);
            let (volume, _) = tools::run(&mut ffmpeg, cancel, |out| moments::read_volume(BufReader::with_capacity(1 << 16, out))).map_err(tools::tail)?;
            let volume = volume.map_err(text)?;
            // O YouTube as vezes para de entregar no meio e o yt-dlp da o arquivo por pronto.
            let heard = volume.len() as f64 / moments::PER_SECOND as f64;
            if heard < info["duration"].as_f64().unwrap_or(0.0) * 0.95 { Err(Error::Message("err.clipsCut".into())) } else { Ok(volume) }
        };
        let volume = match listen(SOUND, "sound") {
            Err(Error::Message(_)) if !cancel.load(Ordering::Relaxed) => listen(SOUND_AGAIN, "again"),
            other => other,
        };
        let _ = (chat.join(), words.join()); // a falta de um deles so deixa a escolha menos precisa
        let volume = volume?;
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let find = |start: &str, ext: &str| {
            let entries = std::fs::read_dir(raw).ok()?;
            entries.filter_map(Result::ok).map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(start)) && p.extension().is_some_and(|e| e == ext))
        };
        let messages = find("chat", "json").and_then(|p| std::fs::File::open(p).ok()).map(|f| moments::read_chat(BufReader::new(f).lines().map_while(Result::ok)));
        let words = find("cap", "json3").and_then(|p| read_json::<Value>(&p)).map(|json| moments::read_captions(&json));
        Ok(Source { volume, words: words.unwrap_or_default(), messages: messages.unwrap_or_default() })
    })
}

/// Legenda automatica no idioma falado; sem ela, a que o canal enviou nesse idioma.
fn caption_language(info: &Value) -> Option<String> {
    let spoken = info["language"].as_str().unwrap_or("");
    let automatic = info["automatic_captions"].as_object();
    // Cada dublagem tambem tem a sua legenda "-orig": vale a do idioma falado de verdade.
    let base = |lang: &str| lang.split('-').next().unwrap_or("").to_ascii_lowercase();
    let originals = || automatic.into_iter().flat_map(|m| m.keys()).filter(|k| k.ends_with("-orig"));
    let same = originals().find(|k| base(k) == base(spoken)).cloned();
    let listed = |map: Option<&serde_json::Map<String, Value>>| map.is_some_and(|m| m.contains_key(spoken));
    same.or_else(|| (listed(automatic) || listed(info["subtitles"].as_object())).then(|| spoken.to_string())).or_else(|| originals().next().cloned())
}

fn find_moments(dir: &Path, id: &str, url: &str, info: &Value, access: &[String], cancel: &AtomicBool, tell: &(dyn Fn(&'static str, Option<f64>, usize, usize) + Sync)) -> Result<Live, Error> {
    if matches!(info["live_status"].as_str(), Some("is_live" | "is_upcoming" | "post_live")) {
        return Err(Error::Message("err.clipsLive".into()));
    }
    let raw = dir.join("raw");
    let source = fetch_source(&raw, url, info, access, cancel, &|percent| tell("sound", Some(percent), 0, 0))?;
    tell("moments", None, 0, 0);
    let empty = Vec::new();
    let replays: Vec<(f64, f64, f64)> = info["heatmap"].as_array().unwrap_or(&empty).iter().filter_map(|h| Some((h["start_time"].as_f64()?, h["end_time"].as_f64()?, h["value"].as_f64()?))).collect();
    let found = moments::find(&source.volume, &source.words, &source.messages, &replays, WANTED).map_err(Error::Message)?;
    const BARS: usize = 600;
    let n = found.score.len();
    let curve = (0..BARS.min(n)).map(|i| found.score[i * n / BARS.min(n)..(i + 1) * n / BARS.min(n)].iter().copied().fold(0.0, f64::max)).collect();
    let live = Live {
        id: id.into(),
        url: url.into(),
        title: info["title"].as_str().unwrap_or(id).into(),
        duration: n as f64,
        thumb: info["thumbnail"].as_str().unwrap_or("").into(),
        created: crate::history::now(),
        ready: false,
        has_chat: !source.messages.is_empty(),
        curve,
        clips: found.moments.into_iter().enumerate().map(|(i, moment)| Clip { id: i as u32 + 1, moment, base: 0.0, length: 0.0 }).collect(),
    };
    write_json(&dir.join("live.json"), &live).map_err(text)?;
    let _ = std::fs::remove_dir_all(raw); // chat, legenda e som ja cumpriram o papel deles
    Ok(live)
}

// ---------------------------------------------------------------- baixar e analisar os trechos

/// Enderecos diretos do video: um so, ou imagem e som separados.
fn stream_urls(url: &str, access: &[String], cancel: &AtomicBool) -> Result<Vec<String>, Error> {
    let (out, _) = tools::run(&mut yt_dlp(access, &["-f", PICTURE, "-g"], url)?, cancel, tools::read_all).map_err(yt_error)?;
    let urls: Vec<String> = String::from_utf8_lossy(&out).lines().map(str::trim).filter(|l| l.starts_with("http")).map(String::from).collect();
    if urls.is_empty() { Err(Error::Message("err.ytNoFile".into())) } else { Ok(urls) }
}

fn download_section(urls: &[String], from: f64, seconds: f64, target: &Path, cancel: &AtomicBool) -> Result<(), Error> {
    let part = target.with_extension("part.mp4");
    let mut command = tools::tool("ffmpeg")?;
    command.args(["-nostdin", "-v", "error", "-y"]);
    for url in urls.iter().take(2) {
        command.args(["-rw_timeout", "30000000", "-ss", &format!("{from:.2}"), "-t", &format!("{seconds:.2}"), "-i", url]);
    }
    command.args(["-map", "0:v:0", "-map", if urls.len() > 1 { "1:a:0" } else { "0:a:0" }, "-c", "copy", "-movflags", "+faststart"]).arg(&part);
    let result = tools::run(&mut command, cancel, tools::read_all).map_err(tools::tail).and_then(|_| {
        // Um trecho cortado no meio tambem termina "sem erro".
        if video_seconds(&part, cancel)? < seconds - 5.0 { Err(Error::Message("err.clipsCut".into())) } else { Ok(()) }
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result?;
    std::fs::rename(part, target).map_err(text)
}

fn video_seconds(path: &Path, cancel: &AtomicBool) -> Result<f64, Error> {
    let mut command = tools::tool("ffprobe")?;
    command.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=duration", "-of", "csv=p=0"]).arg(path);
    let (out, _) = tools::run(&mut command, cancel, tools::read_all).map_err(tools::tail)?;
    String::from_utf8_lossy(&out).trim().trim_end_matches(',').parse().map_err(|_| Error::Message("err.ffmpegFailed".into()))
}

/// Decodifica uma vez so: quadros pequenos para a analise e os instantes de corte de cena.
fn read_section(path: &Path, seconds: f64, cancel: &AtomicBool) -> Result<Vec<Scene>, Error> {
    let mut detector = face::Detector::new().map_err(Error::Message)?;
    let mut command = tools::tool("ffmpeg")?;
    let filter = format!("scale={}:{}:flags=fast_bilinear,scdet=threshold=14,fps={},format=bgr24", face::WIDTH, face::HEIGHT, frame::FPS);
    command.args(["-nostdin", "-hide_banner", "-i"]).arg(path).args(["-an", "-vf", &filter, "-f", "rawvideo", "-"]);
    let (frames, log) = tools::run(&mut command, cancel, |mut out| -> Result<frame::Frames, String> {
        let mut frames = frame::Frames::default();
        let mut bgr = vec![0u8; face::WIDTH * face::HEIGHT * 3];
        while out.read_exact(&mut bgr).is_ok() {
            frames.push(&bgr, &mut detector)?;
        }
        Ok(frames)
    })
    .map_err(tools::tail)?;
    let frames = frames.map_err(Error::Message)?;
    if frames.len() == 0 {
        return Err(Error::Message("err.ffmpegFailed".into()));
    }
    Ok(frame::analyse(&frames, &cut_times(&log, seconds)))
}

fn cut_times(log: &str, seconds: f64) -> Vec<f64> {
    let mut cuts = vec![0.0];
    for line in log.lines() {
        let time = line.split_once("lavfi.scd.time:").and_then(|(_, rest)| rest.split_whitespace().next()).and_then(|t| t.parse::<f64>().ok());
        if let Some(t) = time.filter(|t| t - cuts[cuts.len() - 1] > 1.0 && seconds - t > 1.0) {
            cuts.push(t);
        }
    }
    cuts.push(seconds);
    cuts
}

/// Baixa e analisa um clipe; o que ja estiver pronto no disco nao e refeito.
fn prepare(dir: &Path, clip: &Clip, duration: f64, urls: &[String], cancel: &AtomicBool) -> Result<Clip, Error> {
    let from = (clip.moment.start - MARGIN).max(0.0);
    let to = (clip.moment.end + MARGIN).min(duration);
    let video = section(dir, clip.id, "mp4");
    if !video.is_file() {
        // Uma falha de rede no meio de doze trechos e comum: tenta mais uma vez antes de desistir.
        if let Err(Error::Message(_)) = download_section(urls, from, to - from, &video, cancel) {
            download_section(urls, from, to - from, &video, cancel)?;
        }
    }
    let seconds = video_seconds(&video, cancel)?;
    let scenes = section(dir, clip.id, "json");
    if frame::load_scenes(&scenes).is_none() {
        frame::save_scenes(&read_section(&video, seconds, cancel)?, &scenes).map_err(text)?;
    }
    // Foto do auge: o editor monta a miniatura com ela, no layout escolhido.
    let photo = section(dir, clip.id, "jpg");
    if !photo.is_file() {
        let at = (clip.moment.peak as f64 - from).max(0.0).min((seconds - 1.0).max(0.0));
        let mut command = tools::tool("ffmpeg")?;
        command.args(["-nostdin", "-v", "error", "-y", "-ss", &format!("{at:.2}"), "-i"]).arg(&video).args(["-frames:v", "1", "-vf", "scale=960:540", "-q:v", "4"]).arg(&photo);
        tools::run(&mut command, cancel, tools::read_all).map_err(tools::tail)?;
    }
    Ok(Clip { base: hundredths(from), length: hundredths(seconds), ..clip.clone() })
}

fn hundredths(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Divide o trabalho entre `threads`; o primeiro erro para os outros.
fn in_parallel<T: Sync, R: Send>(items: &[T], threads: usize, cancel: &AtomicBool, work: impl Fn(&T) -> Result<R, Error> + Sync) -> Result<Vec<R>, Error> {
    let (next, failure) = (AtomicUsize::new(0), Mutex::new(None));
    let results: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads.min(items.len()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= items.len() || cancel.load(Ordering::Relaxed) || failure.lock().unwrap().is_some() {
                    return;
                }
                match work(&items[i]) {
                    Ok(value) => results.lock().unwrap().push((i, value)),
                    Err(error) => {
                        failure.lock().unwrap().get_or_insert(error);
                        return;
                    }
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().unwrap() {
        return Err(error);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|r| r.0);
    Ok(results.into_iter().map(|r| r.1).collect())
}

fn prepare_live(app: &AppHandle, id: &str, cancel: &AtomicBool, tell: &(dyn Fn(&str, &'static str, Option<f64>, usize, usize) + Sync)) -> Result<Live, Error> {
    let url = format!("https://www.youtube.com/watch?v={id}");
    let dir = live_dir(app, id).map_err(Error::Message)?;
    std::fs::create_dir_all(dir.join("sections")).map_err(text)?;
    let known: Option<Live> = read_json(&dir.join("live.json"));
    let title = Mutex::new(known.as_ref().map(|l| l.title.clone()).unwrap_or_default());
    let say = |stage, percent, done, total| tell(&title.lock().unwrap(), stage, percent, done, total);
    say("access", None, 0, 0);
    let logins = crate::logins_for(app, &url);
    let mut read = |access: &[String]| {
        let (json, _) = tools::run(&mut yt_dlp(access, &["-J"], &url)?, cancel, tools::read_all).map_err(yt_error)?;
        serde_json::from_slice::<Value>(&json).map_err(|_| Error::Message("err.ytFailed".into()))
    };
    let (info, access) = youtube::with_access(&url, &logins, &mut |login| crate::remember_login(app, &url, login), &mut read)?;
    *title.lock().unwrap() = info["title"].as_str().unwrap_or(id).to_string();
    let mut live = match known {
        Some(live) => live,
        None => {
            say("sound", Some(0.0), 0, 0);
            find_moments(&dir, id, &url, &info, &access, cancel, &say)?
        }
    };
    let total = live.clips.len();
    say("sections", None, 0, total);
    let urls = stream_urls(&url, &access, cancel)?;
    let done = AtomicUsize::new(0);
    live.clips = in_parallel(&live.clips, DOWNLOADS, cancel, |clip| {
        let ready = prepare(&dir, clip, live.duration, &urls, cancel)?;
        say("sections", None, done.fetch_add(1, Ordering::Relaxed) + 1, total);
        Ok(ready)
    })?;
    live.ready = true;
    write_json(&dir.join("live.json"), &live).map_err(text)?;
    Ok(live)
}

// ---------------------------------------------------------------- gerar os clipes

#[derive(Deserialize)]
pub struct Wanted {
    id: u32,
    start: f64,
    end: f64,
    #[serde(default)]
    layouts: Option<Layouts>,
    #[serde(default)]
    wide: bool,
}

fn clip_name(title: &str, start: f64) -> String {
    let title: String = title.chars().take(60).collect();
    let title = crate::models::clean_segment(&title);
    let s = start.max(0.0) as u64;
    format!("{} - {}h{:02}m{:02}", if title.is_empty() { "Live" } else { &title }, s / 3600, s / 60 % 60, s % 60)
}

#[allow(clippy::too_many_arguments)]
fn render(dir: &Path, live: &Live, wanted: &Wanted, out: &Path, gpu: Option<&str>, names: &Mutex<()>, cancel: &AtomicBool, on_part: &dyn Fn(f64)) -> Result<PathBuf, Error> {
    let clip = live.clips.iter().find(|c| c.id == wanted.id).ok_or_else(|| Error::Message("err.clipsGone".into()))?;
    let scenes = frame::load_scenes(&section(dir, clip.id, "json")).ok_or_else(|| Error::Message("err.clipsGone".into()))?;
    let plans = frame::resolve(&scenes, wanted.layouts.as_ref().unwrap_or(&HashMap::new()), wanted.wide).map_err(Error::Message)?;
    let (start, end) = ((wanted.start - clip.base).max(0.0), (wanted.end - clip.base).min(clip.length));
    if !(end - start >= 1.0) {
        return Err(Error::Message("err.clipsGone".into()));
    }
    let graph = format!("{};\n[0:a]atrim={start:.4}:{end:.4},asetpts=PTS-STARTPTS[a]", frame::filter(&plans, start, end, 1.0, None, wanted.wide));
    // O mesmo clipe pode sair nas duas versoes ao mesmo tempo.
    let shape = if wanted.wide { "-16x9" } else { "" };
    let script = dir.join(format!("render-{:02}{shape}.txt", clip.id));
    let part = out.join(format!("frey-{}-{:02}{shape}.parte.mp4", live.id, clip.id));
    std::fs::write(&script, graph).map_err(text)?;
    let mut result = Err(Error::Message("err.ffmpegFailed".into()));
    for encoder in gpu.map(Some).into_iter().chain([None]) {
        let mut command = tools::tool("ffmpeg")?;
        command.args(["-nostdin", "-hide_banner", "-v", "error", "-y", "-i"]).arg(section(dir, clip.id, "mp4")).arg("-/filter_complex").arg(&script);
        command.args(["-map", "[v]", "-map", "[a]"]).args(crate::convert::video_encoder(QUALITY, encoder));
        command.args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart", "-progress", "pipe:1", "-nostats"]).arg(&part);
        result = tools::run(&mut command, cancel, |stdout| {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(at) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                    on_part((at / 1e6 / (end - start)).clamp(0.0, 1.0));
                }
            }
        })
        .map(|_| ())
        .map_err(tools::tail);
        if !matches!(result, Err(Error::Message(_))) {
            break;
        }
    }
    let _ = std::fs::remove_file(&script);
    if let Err(error) = result {
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    // Um de cada vez: dois clipes nunca escolhem o mesmo nome livre, e nada que ja existia e trocado.
    let _one = names.lock().unwrap();
    let file = crate::convert::output_path(&out.join(format!("{}{}.mp4", clip_name(&live.title, wanted.start), if wanted.wide { " (16x9)" } else { "" })), "mp4", None);
    std::fs::rename(&part, &file).map_err(text)?;
    Ok(file)
}

fn output_dir(app: &AppHandle) -> PathBuf {
    let chosen = app.state::<Shared>().settings.lock().unwrap().clipes_destino.clone();
    if chosen.is_empty() { app.path().video_dir().or_else(|_| app.path().home_dir()).unwrap_or_default().join("Frey Clipes") } else { PathBuf::from(chosen) }
}

// ---------------------------------------------------------------- comandos

#[derive(Serialize)]
pub struct Summary {
    id: String,
    title: String,
    thumb: String,
    duration: f64,
    created: u64,
    ready: bool,
    clips: usize,
    approved: usize,
    bytes: u64,
}

#[derive(Serialize)]
pub struct Overview {
    lives: Vec<Summary>,
    find: Option<Progress>,
}

#[tauri::command(async)]
pub fn clips_list(app: AppHandle, jobs: State<'_, Jobs>) -> Overview {
    let mut lives: Vec<Summary> = std::fs::read_dir(root(&app))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let dir = entry.path();
            let live: Live = read_json(&dir.join("live.json"))?;
            let choices: Choices = read_json(&dir.join("choices.json")).unwrap_or_default();
            let approved = choices.values().filter(|c| c.vote == "yes").count();
            Some(Summary { id: live.id, title: live.title, thumb: live.thumb, duration: live.duration, created: live.created, ready: live.ready, clips: live.clips.len(), approved, bytes: folder_size(&dir) })
        })
        .collect();
    lives.sort_by_key(|l| std::cmp::Reverse(l.created));
    Overview { lives, find: jobs.find.running() }
}

#[tauri::command]
pub fn clips_start(app: AppHandle, jobs: State<Jobs>, url: String) -> Result<(), String> {
    let id = video_id(&url).ok_or("err.clipsLink")?;
    let cancel = jobs.find.start()?;
    std::thread::spawn(move || {
        let jobs = app.state::<Jobs>();
        let progress = |title: &str, stage, percent, done, total| Progress { job: "find", id: id.clone(), title: title.into(), stage, percent, done, total, state: "running", message: String::new() };
        let tell = |title: &str, stage, percent: Option<f64>, done, total| jobs.find.tell(&app, progress(title, stage, percent, done, total));
        let result = prepare_live(&app, &id, &cancel, &tell);
        let mut last = jobs.find.last.lock().unwrap().clone().unwrap_or_default();
        last.percent = None;
        match result {
            Ok(live) => {
                last.state = "done";
                last.total = live.clips.len();
                notify(&app, "notifyClipsFound", &[&live.clips.len().to_string()]);
            }
            Err(Error::Cancelled) => last.state = "cancelled",
            Err(Error::Message(message)) => (last.state, last.message) = ("fail", message),
        }
        if last.state != "done" {
            // Sem nada aproveitavel, a pasta nao fica para tras.
            if let Ok(dir) = live_dir(&app, &id) {
                let _ = std::fs::remove_dir_all(dir.join("raw"));
                if !dir.join("live.json").is_file() {
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
        }
        jobs.find.tell(&app, last);
    });
    Ok(())
}

/// Avisa pelo Windows so quando ninguem esta olhando para o painel ou para o editor.
fn notify(app: &AppHandle, key: &str, args: &[&str]) {
    let seen = ["panel", WINDOW].iter().filter_map(|l| app.get_webview_window(l)).any(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false));
    if seen {
        return;
    }
    let mut body = crate::i18n::native(&crate::language(app), key);
    for (i, arg) in args.iter().enumerate() {
        body = body.replace(&format!("{{{i}}}"), arg);
    }
    let _ = app.notification().builder().title("Frey Project").body(body).show();
}

#[tauri::command]
pub fn clips_cancel(jobs: State<Jobs>, job: String) {
    if job == "render" { jobs.render.stop() } else { jobs.find.stop() }
}

/// Apaga os trechos baixados desta live. Os clipes ja gerados ficam na pasta do usuario.
#[tauri::command(async)]
pub fn clips_delete(app: AppHandle, jobs: State<'_, Jobs>, id: String) -> Result<(), String> {
    let dir = live_dir(&app, &id)?;
    for slot in [&jobs.find, &jobs.render] {
        let busy = slot.cancel.lock().unwrap().is_some();
        if busy && slot.last.lock().unwrap().as_ref().is_none_or(|p| p.id == id) {
            return Err("err.clipsBusy".into());
        }
    }
    if *jobs.open.lock().unwrap() == id {
        if let Some(window) = app.get_webview_window(WINDOW) {
            let _ = window.destroy();
        }
    }
    jobs.scenes.lock().unwrap().clear();
    // O navegador do editor pode levar um instante para soltar o video.
    for _ in 0..20 {
        if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    Err("err.clipsDelete".into())
}

/// Assincrono: criar janela num comando sincrono trava a thread principal no Windows.
#[tauri::command(async)]
pub fn clips_open(app: AppHandle, jobs: State<'_, Jobs>, id: String) -> Result<(), String> {
    let (_, live) = load_live(&app, &id)?;
    if !live.ready {
        return Err("err.clipsGone".into());
    }
    let page = format!("clips.html?live={id}");
    let same = std::mem::replace(&mut *jobs.open.lock().unwrap(), id.clone()) == id;
    if let Some(window) = app.get_webview_window(WINDOW) {
        if !same {
            let _ = window.emit_to(WINDOW, "clips-open", &id);
        }
        let _ = window.unminimize();
        let _ = window.set_focus();
    } else {
        WebviewWindowBuilder::new(&app, WINDOW, WebviewUrl::App(page.into()))
            .title("Frey Clipes")
            .inner_size(1320.0, 860.0)
            .min_inner_size(980.0, 640.0)
            .center()
            .theme(Some(tauri::Theme::Dark))
            .background_color(tauri::window::Color(14, 14, 14, 255))
            .build()
            .map_err(|e| e.to_string())?;
    }
    let _ = crate::panel(&app).hide();
    Ok(())
}

#[derive(Serialize)]
pub struct ClipData {
    #[serde(flatten)]
    clip: Clip,
    video: PathBuf,
    photo: PathBuf,
    plans: Vec<Plan>,
    wide_plans: Vec<Plan>,
}

#[derive(Serialize)]
pub struct LiveData {
    title: String,
    duration: f64,
    has_chat: bool,
    curve: Vec<f64>,
    clips: Vec<ClipData>,
    choices: Choices,
    saved: Vec<SavedLayout>,
    dest: PathBuf,
    language: String,
    render: Option<Progress>,
}

fn scenes_of(jobs: &Jobs, path: &Path) -> Result<Arc<Vec<Scene>>, String> {
    if let Some(known) = jobs.scenes.lock().unwrap().get(path) {
        return Ok(known.clone());
    }
    let scenes = Arc::new(frame::load_scenes(path).ok_or("err.clipsGone")?);
    jobs.scenes.lock().unwrap().insert(path.to_path_buf(), scenes.clone());
    Ok(scenes)
}

#[tauri::command(async)]
pub fn clips_data(app: AppHandle, jobs: State<'_, Jobs>, id: String) -> Result<LiveData, String> {
    let (dir, live) = load_live(&app, &id)?;
    app.asset_protocol_scope().allow_directory(root(&app), true).map_err(|e| e.to_string())?;
    jobs.scenes.lock().unwrap().clear();
    let choices: Choices = read_json(&dir.join("choices.json")).unwrap_or_default();
    let none = HashMap::new();
    let mut clips = Vec::new();
    for clip in live.clips {
        let scenes = scenes_of(&jobs, &section(&dir, clip.id, "json"))?;
        let choice = choices.get(&clip.id);
        let plans = |layouts: Option<&Layouts>, wide| frame::resolve(&scenes, layouts.unwrap_or(&none), wide).or_else(|_| frame::resolve(&scenes, &none, wide));
        let (tall, wide_plans) = (plans(choice.and_then(|c| c.layouts.as_ref()), false)?, plans(choice.and_then(|c| c.wide.as_ref()), true)?);
        clips.push(ClipData { video: section(&dir, clip.id, "mp4"), photo: section(&dir, clip.id, "jpg"), clip, plans: tall, wide_plans });
    }
    let saved = read_json(&root(&app).join("layouts.json")).unwrap_or_default();
    let render = jobs.render.running().filter(|p| p.id == id);
    Ok(LiveData { title: live.title, duration: live.duration, has_chat: live.has_chat, curve: live.curve, clips, choices, saved, dest: output_dir(&app), language: crate::language(&app), render })
}

/// O mesmo calculo que gera o clipe final, para o editor desenhar igual.
#[tauri::command(async)]
pub fn clips_camera(app: AppHandle, jobs: State<'_, Jobs>, id: String, clip: u32, layouts: Option<Layouts>, wide: bool) -> Result<Vec<Plan>, String> {
    let scenes = scenes_of(&jobs, &section(&live_dir(&app, &id)?, clip, "json"))?;
    frame::resolve(&scenes, &layouts.unwrap_or_default(), wide)
}

#[tauri::command(async)]
pub fn clips_choices(app: AppHandle, jobs: State<'_, Jobs>, id: String, choices: Choices) -> Result<(), String> {
    let (dir, _) = load_live(&app, &id)?;
    let _one = jobs.files.lock().unwrap();
    write_json(&dir.join("choices.json"), &choices).map_err(|e| code("err.diskWrite", &[&e.to_string()]))
}

/// Modelos salvos valem para todas as lives.
#[tauri::command(async)]
pub fn clips_layouts(app: AppHandle, jobs: State<'_, Jobs>, saved: Vec<SavedLayout>) -> Result<(), String> {
    let saved = saved.into_iter().take(40).map(|s| Ok(SavedLayout { name: s.name.chars().take(30).collect(), layout: frame::clean(&s.layout, s.wide)?, wide: s.wide })).collect::<Result<Vec<_>, String>>()?;
    let _one = jobs.files.lock().unwrap();
    write_json(&root(&app).join("layouts.json"), &saved).map_err(|e| code("err.diskWrite", &[&e.to_string()]))
}

#[tauri::command]
pub fn clips_render(app: AppHandle, jobs: State<Jobs>, id: String, clips: Vec<Wanted>) -> Result<(), String> {
    let (dir, live) = load_live(&app, &id)?;
    if clips.is_empty() {
        return Err("err.clipsPick".into());
    }
    let out = output_dir(&app);
    std::fs::create_dir_all(&out).map_err(|e| code("err.outDir", &[&e.to_string()]))?;
    let cancel = jobs.render.start()?;
    std::thread::spawn(move || {
        let jobs = app.state::<Jobs>();
        let total = clips.len();
        let base = Progress { job: "render", id: id.clone(), title: live.title.clone(), stage: "render", total, state: "running", ..Progress::default() };
        jobs.render.tell(&app, Progress { percent: Some(0.0), ..base.clone() });
        let gpu = crate::cached_gpu(&app);
        let parts = Mutex::new((vec![0.0f64; total], 0i64));
        let (names, finished) = (Mutex::new(()), AtomicUsize::new(0));
        let order: Vec<usize> = (0..total).collect();
        let result = in_parallel(&order, RENDERS, &cancel, |&i| {
            let on_part = |part: f64| {
                let mut state = parts.lock().unwrap();
                state.0[i] = part;
                let percent = state.0.iter().sum::<f64>() / total as f64 * 100.0;
                if percent as i64 > state.1 {
                    state.1 = percent as i64;
                    jobs.render.tell(&app, Progress { percent: Some(percent), done: finished.load(Ordering::Relaxed), ..base.clone() });
                }
            };
            let file = render(&dir, &live, &clips[i], &out, gpu.as_deref(), &names, &cancel, &on_part)?;
            finished.fetch_add(1, Ordering::Relaxed);
            on_part(1.0);
            Ok(file)
        });
        let mut last = Progress { done: finished.load(Ordering::Relaxed), ..base.clone() };
        match result {
            Ok(files) => {
                last.state = "done";
                last.done = files.len();
                notify(&app, "notifyClipsDone", &[&files.len().to_string()]);
            }
            Err(Error::Cancelled) => last.state = "cancelled",
            Err(Error::Message(message)) => (last.state, last.message) = ("fail", message),
        }
        jobs.render.tell(&app, last);
    });
    Ok(())
}

#[tauri::command(async)]
pub fn clips_pick_dir(app: AppHandle) -> Option<PathBuf> {
    let title = crate::i18n::native(&crate::language(&app), "dialogClips");
    let mut dialog = app.dialog().file().set_title(title);
    if let Some(window) = app.get_webview_window(WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    let current = output_dir(&app);
    if current.is_dir() {
        dialog = dialog.set_directory(current);
    }
    let path = dialog.blocking_pick_folder()?.into_path().ok()?;
    let state = app.state::<Shared>();
    let mut settings = state.settings.lock().unwrap();
    settings.clipes_destino = path.display().to_string();
    crate::save_settings(&app, &settings);
    Some(path)
}

#[tauri::command(async)]
pub fn clips_open_dir(app: AppHandle) {
    let dir = output_dir(&app);
    let _ = std::fs::create_dir_all(&dir);
    crate::open_folder(&dir);
}

#[cfg(test)]
mod tests;
