//! Enquadra um trecho 16:9 em 9:16 ou, com `wide`, em 16:9.
//!
//! `analyse` guarda o que existe em cada cena (pessoa, conteudo do jogo). `resolve` junta isso com um layout
//! (quadros livres, ou o automatico) e devolve o caminho da camera. O editor e o ffmpeg usam o mesmo resultado.
//! A camera fica parada; so desliza quando o assunto sai da zona de conforto, e nunca atravessa um corte.

use super::face::{Detector, Face, HEIGHT as LH, WIDTH as LW};
use super::stats::{clip, interp, median, py_round};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

pub const FPS: usize = 5; // analise leve
const RATE: f64 = FPS as f64;
const W: f64 = 1920.0;
const H: f64 = 1080.0; // base de todas as contas
pub const OUT_W: f64 = 1080.0;
pub const OUT_H: f64 = 1920.0;

/// Tamanho do clipe final.
pub fn size(wide: bool) -> (f64, f64) {
    if wide { (OUT_H, OUT_W) } else { (OUT_W, OUT_H) }
}

const GAME_H: f64 = 1060.0;
const FACE_H: f64 = 860.0; // os dois paineis do layout dividido
const FULL_CAMERA_FACE: f64 = 0.29; // altura do rosto / altura da tela
const MAX_PANELS: usize = 8;
const SMALL_W: usize = 160;
const SMALL_H: usize = 90;

/// split: webcam pequena sobre o jogo. follow: camera cheia. full: nada seguro para recortar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Split,
    Follow,
    Full,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub from: f64,
    pub to: f64,
    pub kind: Kind,
    pub person: Option<Person>,
    /// Uma linha de 640 colunas por quadro: onde esta o conteudo do jogo. Vai para um arquivo binario ao lado.
    #[serde(skip)]
    pub game: Vec<Vec<f32>>,
    #[serde(default)]
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Camera {
    Fixed,
    Person,
    Game,
}

/// O que o quadro mostra: so para o nome e o icone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Game,
    Face,
    Screen,
    #[default]
    Extra,
}

/// x, y, w, h em pixels do clipe final (1080x1920 ou 1920x1080); sx, sy (centro) e sw (largura) do recorte em pixels de 1920x1080.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    #[serde(default)]
    pub role: Role,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub camera: Camera,
    pub sx: f64,
    pub sy: f64,
    pub sw: f64,
    /// Entrada e saida, em segundos do trecho baixado. Sem valor: o tempo todo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// "blur" ou "#rrggbb".
    pub background: String,
    pub panels: Vec<Panel>,
}

pub type Layouts = HashMap<Kind, Layout>;

/// Posicao inicial e os deslizes (t0, t1, de, para).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraPath(pub f64, pub Vec<(f64, f64, f64, f64)>);

impl CameraPath {
    fn end(&self) -> f64 {
        self.1.last().map_or(self.0, |m| m.3)
    }
    fn stops(&self) -> impl Iterator<Item = f64> + '_ {
        std::iter::once(self.0).chain(self.1.iter().flat_map(|m| [m.2, m.3]))
    }
    fn minus(&self, offset: f64) -> CameraPath {
        CameraPath(self.0 - offset, self.1.iter().map(|m| (m.0, m.1, m.2 - offset, m.3 - offset)).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub sw: f64,
    pub sh: f64,
    pub cx: CameraPath,
    pub cy: CameraPath,
    #[serde(skip)]
    pub from: Option<f64>,
    #[serde(skip)]
    pub to: Option<f64>,
}

impl Placed {
    /// Aparece do comeco ao fim do pedaco [a, b]?
    fn always(&self, a: f64, b: f64) -> bool {
        self.from.is_none_or(|t| t <= a) && self.to.is_none_or(|t| t >= b)
    }
    fn appears(&self, a: f64, b: f64) -> bool {
        self.from.is_none_or(|t| t < b) && self.to.is_none_or(|t| t > a)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FacePlace {
    pub x: f64,
    pub y: f64,
    pub h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Plan {
    pub from: f64,
    pub to: f64,
    pub kind: Kind,
    /// Rosto encontrado na cena, para os modelos prontos do editor.
    pub face: Option<FacePlace>,
    pub layout: Layout,
    pub panels: Vec<Placed>,
}

// ---------------------------------------------------------------- analise

/// Quadros pequenos do trecho, guardados so em cinza: a cor so serve para achar rostos.
#[derive(Default)]
pub struct Frames {
    /// Cinza desfocado de 640x360.
    blurred: Vec<Vec<u8>>,
    /// Cinza de 160x90.
    small: Vec<Vec<u8>>,
    /// (x, y, largura, altura) em pixels de 1920x1080.
    pub faces: Vec<Vec<[f64; 4]>>,
}

impl Frames {
    pub fn push(&mut self, bgr: &[u8], detector: &mut Detector) -> Result<(), String> {
        let k = W / LW as f64;
        let big = |f: &Face| [f.x as f64 * k, f.y as f64 * k, f.w as f64 * k, f.h as f64 * k];
        self.faces.push(detector.detect(bgr)?.iter().map(big).filter(|f| f[3] > 60.0).collect());
        let gray: Vec<u8> = bgr.chunks_exact(3).map(|p| ((p[0] as u32 * 3735 + p[1] as u32 * 19235 + p[2] as u32 * 9798 + 16384) >> 15) as u8).collect();
        self.small.push(shrink(&gray));
        self.blurred.push(blur(&gray));
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.faces.len()
    }
}

fn shrink(gray: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(SMALL_W * SMALL_H);
    for y in 0..SMALL_H {
        for x in 0..SMALL_W {
            let at = |dy: usize, dx: usize| gray[(y * 4 + dy) * LW + x * 4 + dx] as u32;
            out.push(((at(1, 1) + at(1, 2) + at(2, 1) + at(2, 2) + 2) / 4) as u8);
        }
    }
    out
}

/// Espelha sem repetir a borda.
fn mirror(i: isize, n: usize) -> usize {
    let last = n as isize - 1;
    (if i < 0 { -i } else if i > last { 2 * last - i } else { i }) as usize
}

fn blur(gray: &[u8]) -> Vec<u8> {
    const K: [u32; 5] = [1, 4, 6, 4, 1];
    let mut rows = vec![0u32; LW * LH];
    for y in 0..LH {
        let line = &gray[y * LW..(y + 1) * LW];
        for x in 0..LW {
            rows[y * LW + x] = (0..5).map(|i| K[i] * line[mirror(x as isize + i as isize - 2, LW)] as u32).sum();
        }
    }
    let mut out = vec![0u8; LW * LH];
    for y in 0..LH {
        let from: [usize; 5] = std::array::from_fn(|i| mirror(y as isize + i as isize - 2, LH) * LW);
        for x in 0..LW {
            out[y * LW + x] = (((0..5).map(|i| K[i] * rows[from[i] + x]).sum::<u32>() + 128) >> 8) as u8;
        }
    }
    out
}

#[derive(Clone, Copy)]
struct Seen {
    frame: usize,
    x: f64,
    y: f64,
    h: f64,
}

/// Quem fica na tela por mais tempo no plano; desenho e rosto de passagem nao seguram a presenca.
/// Com `small`, os buracos sem rosto (levantou, virou de costas) seguem o movimento do corpo.
fn main_person(faces: &[Vec<[f64; 4]>], small: &[Vec<u8>]) -> Option<Person> {
    let mut trails: Vec<Vec<Seen>> = Vec::new();
    for (i, found) in faces.iter().enumerate() {
        for &[x, y, w, h] in found {
            let new = Seen { frame: i, x: x + w / 2.0, y: y + h / 2.0, h };
            let gap = |t: &Vec<Seen>| (new.x - t[t.len() - 1].x).hypot(new.y - t[t.len() - 1].y);
            let best = (0..trails.len())
                .filter(|&k| {
                    let last = trails[k][trails[k].len() - 1];
                    last.frame < i && i - last.frame <= 2 * FPS && gap(&trails[k]) < 1.5 * h && (0.5 < h / last.h && h / last.h < 2.0)
                })
                .min_by(|&a, &b| gap(&trails[a]).total_cmp(&gap(&trails[b])));
            match best {
                Some(k) => trails[k].push(new),
                None => trails.push(vec![new]),
            }
        }
    }
    let height = |t: &[Seen]| median(&t.iter().map(|s| s.h).collect::<Vec<_>>());
    let weight = |t: &[Seen]| t.len() as f64 * height(t).sqrt();
    let mut main = 0;
    for k in 1..trails.len() {
        if weight(&trails[k]) > weight(&trails[main]) {
            main = k;
        }
    }
    let size = height(trails.get(main)?);
    let mut seen: BTreeMap<usize, (f64, f64)> = trails[main].iter().map(|s| (s.frame, (s.x, s.y))).collect();
    // A mesma pessoa pode sair e voltar: junta rostos do mesmo tamanho nos momentos vazios.
    let mut others: Vec<usize> = (0..trails.len()).filter(|&k| k != main).collect();
    others.sort_by_key(|&k| std::cmp::Reverse(trails[k].len()));
    for k in others {
        let ratio = height(&trails[k]) / size;
        if 0.6 < ratio && ratio < 1.6 {
            for s in &trails[k] {
                seen.entry(s.frame).or_insert((s.x, s.y));
            }
        }
    }
    let n = faces.len();
    if (seen.len() as f64) < 0.35 * n as f64 {
        return None;
    }
    if size / H >= FULL_CAMERA_FACE && n > 2 && small.len() == n {
        let moved = column_motion(small);
        for i in 0..n {
            if seen.keys().any(|&k| k.abs_diff(i) <= 3) {
                continue;
            }
            let (a, b) = (i.saturating_sub(4), (i + 4).min(n - 1));
            let e: Vec<f64> = (0..SMALL_W).map(|x| moved[b][x] - moved[a][x]).collect();
            let total: f64 = e.iter().sum();
            if total > 400.0 {
                let mut sum = 0.0;
                let share: Vec<f64> = e.iter().map(|v| { sum += v; sum / total }).collect();
                let columns: Vec<f64> = (0..SMALL_W).map(|x| x as f64).collect();
                seen.insert(i, ((interp(0.5, &share, &columns) + 0.5) * W / SMALL_W as f64, H / 2.0));
            }
        }
    }
    let at: Vec<f64> = seen.keys().map(|&k| k as f64).collect();
    let (xs, ys): (Vec<f64>, Vec<f64>) = seen.values().copied().unzip();
    let along = |v: &[f64]| (0..n).map(|i| interp(i as f64, &at, v)).collect::<Vec<_>>();
    Some(Person { x: along(&xs), y: along(&ys), h: size })
}

/// Movimento acumulado por coluna ate cada quadro, nas 80 linhas de cima.
fn column_motion(small: &[Vec<u8>]) -> Vec<Vec<f64>> {
    let mut total = vec![0.0; SMALL_W];
    let mut out = vec![total.clone()];
    for pair in small.windows(2) {
        for y in 0..80 {
            for (x, sum) in total.iter_mut().enumerate() {
                let d = pair[0][y * SMALL_W + x].abs_diff(pair[1][y * SMALL_W + x]);
                if d >= 12 {
                    *sum += d as f64;
                }
            }
        }
        out.push(total.clone());
    }
    out
}

/// Onde esta o conteudo do jogo. O que muda ao longo do plano (desenho, partida) vale muito mais que
/// texto parado (listas, menus); o corpo do streamer nao conta, porque ja aparece no quadro do rosto.
fn game_interest(gray: &[Vec<u8>], person: Option<&Person>) -> Vec<Vec<f32>> {
    let (n, k) = (gray.len(), W / LW as f64);
    let start = |v: f64, max: usize| (v.trunc().max(0.0) as usize).min(max);
    // Linhas a partir de `top`, colunas de `left` a `right`.
    let body: Vec<(usize, usize, usize)> = (0..if person.is_some() { n } else { 0 })
        .map(|i| {
            let p = person.unwrap();
            let (x, y, h) = (p.x[i] / k, p.y[i] / k, p.h / k);
            (start(y - h, LH), start(x - 1.7 * h, LW), start(x + 1.7 * h, LW))
        })
        .collect();
    let mut never = vec![true; LW * LH]; // onde o corpo jamais passou
    for &(top, left, right) in &body {
        for y in top..LH {
            if left < right {
                never[y * LW + left..y * LW + right].fill(false);
            }
        }
    }
    let mut changed = vec![0u32; LW * LH];
    let mut moved: Vec<Vec<f64>> = vec![vec![0.0; LW]; n + 1]; // acumulado por coluna
    for i in 0..n {
        let mut columns = moved[i].clone();
        if i > 0 {
            for y in 0..LH {
                let inside = body.get(i).filter(|b| y >= b.0).map_or(0..0, |b| b.1..b.2);
                let line = y * LW;
                for x in 0..LW {
                    let d = gray[i - 1][line + x].abs_diff(gray[i][line + x]).min(60);
                    if d >= 6 && !inside.contains(&x) {
                        columns[x] += d as f64;
                        changed[line + x] += 1;
                    }
                }
            }
        }
        moved[i + 1] = columns;
    }
    let mut overall = vec![0.0f64; LW];
    for (at, &count) in changed.iter().enumerate() {
        if never[at] {
            overall[at % LW] += (count as f64 / n as f64 * 100.0).min(6.0);
        }
    }
    if overall.iter().sum::<f64>() < 200.0 {
        // Tela parada: sobra o desenho das bordas.
        for (sum, edge) in overall.iter_mut().zip(edges(&gray[n / 2], &never)) {
            *sum += edge / 60.0;
        }
    }
    let scale = overall.iter().sum::<f64>().max(1.0);
    (0..n)
        .map(|i| {
            let (a, b) = (&moved[i.saturating_sub(10)], &moved[(i + 10).min(n)]);
            let total = a.iter().zip(b).map(|(a, b)| b - a).sum::<f64>().max(1500.0);
            (0..LW).map(|x| (overall[x] / scale + (b[x] - a[x]) / total * 0.2) as f32).collect()
        })
        .collect()
}

/// Contornos (Sobel) somados por coluna, so onde o corpo nunca passou.
fn edges(gray: &[u8], never: &[bool]) -> Vec<f64> {
    let mut out = vec![0.0; LW];
    for y in 0..LH {
        for (x, sum) in out.iter_mut().enumerate() {
            if !never[y * LW + x] {
                continue;
            }
            let at = |dy: isize, dx: isize| gray[mirror(y as isize + dy, LH) * LW + mirror(x as isize + dx, LW)] as i32;
            let gx = at(-1, 1) + 2 * at(0, 1) + at(1, 1) - at(-1, -1) - 2 * at(0, -1) - at(1, -1);
            let gy = at(1, -1) + 2 * at(1, 0) + at(1, 1) - at(-1, -1) - 2 * at(-1, 0) - at(-1, 1);
            *sum += (gx.abs() + gy.abs()).min(120) as f64;
        }
    }
    out
}

/// `cuts` traz os instantes de corte entre 0 e o fim, os dois incluidos.
pub fn analyse(frames: &Frames, cuts: &[f64]) -> Vec<Scene> {
    let n = frames.len();
    cuts.windows(2)
        .filter(|_| n > 0)
        .map(|c| {
            let index = |t: f64| py_round(t * RATE) as usize;
            let (a, b) = (index(c[0]).min(n - 1), index(c[1]).max(index(c[0]) + 1).min(n));
            let b = b.max(a + 1);
            let person = if b - a >= 3 { main_person(&frames.faces[a..b], &frames.small[a..b]) } else { None };
            let kind = match &person {
                None => Kind::Full,
                Some(p) if p.h / H >= FULL_CAMERA_FACE => Kind::Follow,
                Some(_) => Kind::Split,
            };
            let game = game_interest(&frames.blurred[a..b], person.as_ref());
            Scene { from: c[0], to: c[1], kind, person, rows: game.len(), game }
        })
        .collect()
}

pub fn save_scenes(scenes: &[Scene], path: &Path) -> std::io::Result<()> {
    let bytes: Vec<u8> = scenes.iter().flat_map(|s| s.game.iter().flatten()).flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(path.with_extension("game"), bytes)?;
    super::write_json(path, &scenes)
}

pub fn load_scenes(path: &Path) -> Option<Vec<Scene>> {
    let mut scenes: Vec<Scene> = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let bytes = std::fs::read(path.with_extension("game")).ok()?;
    let mut rows = bytes.chunks_exact(LW * 4);
    if rows.len() != scenes.iter().map(|s| s.rows).sum::<usize>() {
        return None;
    }
    for scene in &mut scenes {
        scene.game = rows.by_ref().take(scene.rows).map(|r| r.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()).collect();
    }
    Some(scenes)
}

// ---------------------------------------------------------------- layout e camera

fn even(v: f64) -> f64 {
    py_round(v / 2.0) * 2.0
}

fn suggested(scene: &Scene, wide: bool) -> Layout {
    if wide {
        // Na horizontal, o automatico e a imagem original inteira.
        let whole = Panel { role: Role::Screen, x: 0.0, y: 0.0, w: OUT_H, h: OUT_W, camera: Camera::Fixed, sx: 960.0, sy: 540.0, sw: W, from: None, to: None };
        return Layout { background: "blur".into(), panels: vec![whole] };
    }
    let panel = |role, y: f64, h: f64, camera, sx, sy, sw| Panel { role, x: 0.0, y, w: OUT_W, h, camera, sx, sy, sw, from: None, to: None };
    let panels = match (&scene.kind, &scene.person) {
        (Kind::Follow, _) => vec![panel(Role::Face, 0.0, OUT_H, Camera::Person, 960.0, 540.0, 607.5)],
        (Kind::Split, Some(p)) => vec![
            panel(Role::Game, 0.0, GAME_H, Camera::Game, 960.0, 540.0, H * OUT_W / GAME_H),
            panel(Role::Face, GAME_H, FACE_H, Camera::Person, median(&p.x), median(&p.y), clip(p.h * 2.35, 400.0, 720.0) * OUT_W / FACE_H),
        ],
        _ => vec![panel(Role::Screen, 656.0, 608.0, Camera::Fixed, 960.0, 540.0, W)],
    };
    Layout { background: "blur".into(), panels }
}

/// Confere um layout que veio do editor ou de arquivo: so numeros finitos, dentro do quadro.
pub fn clean(layout: &Layout, wide: bool) -> Result<Layout, String> {
    let (out_w, out_h) = size(wide);
    const BAD: &str = "err.clipLayout";
    let mut panels = Vec::new();
    for p in layout.panels.iter().take(MAX_PANELS) {
        if [p.x, p.y, p.w, p.h, p.sx, p.sy, p.sw, p.from.unwrap_or(0.0), p.to.unwrap_or(0.0)].iter().any(|v| !v.is_finite()) {
            return Err(BAD.into());
        }
        if p.to.is_some_and(|to| to <= p.from.unwrap_or(0.0)) {
            return Err(BAD.into());
        }
        let (w, h) = (even(clip(p.w, 80.0, out_w)), even(clip(p.h, 80.0, out_h)));
        let (x, y) = (even(clip(p.x, 0.0, out_w - w)), even(clip(p.y, 0.0, out_h - h)));
        // O recorte tem sempre a proporcao do quadro: nada estica.
        let sw = clip(p.sw, 120.0, W.min(H * w / h));
        let sh = sw * h / w;
        panels.push(Panel { role: p.role, x, y, w, h, camera: p.camera, sx: clip(p.sx, sw / 2.0, W - sw / 2.0), sy: clip(p.sy, sh / 2.0, H - sh / 2.0), sw, from: p.from, to: p.to });
    }
    if panels.is_empty() {
        return Err(BAD.into());
    }
    let hex = layout.background.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    Ok(Layout { background: if hex { layout.background.clone() } else { "blur".into() }, panels })
}

/// Caminho da camera a partir de onde o assunto esta, 5 vezes por segundo.
fn slide(target: &[f64], slack: f64, speed: f64) -> CameraPath {
    let m: Vec<f64> = (0..target.len()).map(|i| median(&target[i.saturating_sub(3)..(i + 4).min(target.len())])).collect();
    let until = |i: usize| (i + 2 * FPS).min(m.len());
    let mut pos = median(&m[..until(0)]);
    let (start, mut i, mut moves) = (pos, 0, Vec::new());
    while i < m.len() {
        let next = &m[i..(i + 3).min(m.len())];
        if next.len() == 3 && (next.iter().all(|v| v - pos > slack) || next.iter().all(|v| pos - v > slack)) {
            let new = median(&m[i..until(i)]);
            let time = ((new - pos).abs() / speed).clamp(0.6, 1.6);
            let t0 = (i as f64 / RATE - 0.2).max(0.0);
            moves.push((t0, t0 + time, pos, new));
            pos = new;
            i += (time * RATE).ceil() as usize;
        } else {
            i += 1;
        }
    }
    CameraPath(start, moves)
}

/// Melhor posicao horizontal de uma janela de largura `width`, a cada instante.
fn aim_at_game(game: &[Vec<f32>], width: f64) -> Vec<f64> {
    let window = ((width / W * LW as f64) as usize).min(LW);
    game.iter()
        .map(|row| {
            let mut sum = vec![0.0f64; LW + 1];
            for (x, v) in row.iter().enumerate() {
                sum[x + 1] = sum[x] + *v as f64;
            }
            let inside: Vec<f64> = (0..=LW - window).map(|x| sum[x + window] - sum[x]).collect();
            let best = inside.iter().copied().fold(f64::MIN, f64::max);
            // Entre posicoes quase iguais, prefere o meio delas.
            let good: Vec<f64> = inside.iter().enumerate().filter(|(_, v)| **v >= best - 0.03).map(|(x, _)| x as f64).collect();
            median(&good) * W / LW as f64
        })
        .collect()
}

/// Um corte que muda so a cor do fundo nao e motivo para a camera saltar.
fn join(before: &CameraPath, mut path: CameraPath, limit: f64) -> CameraPath {
    let (end, start) = (before.end(), path.0);
    if (start - end).abs() >= limit {
        return path;
    }
    if let Some(first) = path.1.first_mut() {
        first.2 = end;
    } else if (start - end).abs() > limit * 0.5 {
        path.1.push((0.0, 0.8, end, start));
    }
    CameraPath(end, path.1)
}

/// Sem layout para o tipo de cena, usa o automatico.
pub fn resolve(scenes: &[Scene], layouts: &Layouts, wide: bool) -> Result<Vec<Plan>, String> {
    let mut plans: Vec<Plan> = Vec::new();
    for scene in scenes {
        let before = plans.last().filter(|p| p.kind == scene.kind);
        let layout = match (layouts.get(&scene.kind), before) {
            (Some(chosen), _) => clean(chosen, wide)?,
            (None, Some(plan)) => clean(&plan.layout, wide)?,
            (None, None) => clean(&suggested(scene, wide), wide)?,
        };
        let mut panels = Vec::new();
        for (i, p) in layout.panels.iter().enumerate() {
            let (sw, sh) = (p.sw, p.sw * p.h / p.w);
            let mut x = CameraPath(p.sx - sw / 2.0, vec![]);
            let mut y = CameraPath(p.sy - sh / 2.0, vec![]);
            let inside = |v: &[f64], size: f64, max: f64| v.iter().map(|c| clip(c - size / 2.0, 0.0, max - size)).collect::<Vec<_>>();
            match (p.camera, &scene.person) {
                (Camera::Person, Some(person)) => {
                    x = slide(&inside(&person.x, sw, W), sw * 0.14, 480.0);
                    y = slide(&inside(&person.y, sh, H), sh * 0.16, 320.0);
                }
                (Camera::Game, _) if !scene.game.is_empty() => {
                    let aim: Vec<f64> = aim_at_game(&scene.game, sw).iter().map(|v| clip(*v, 0.0, W - sw)).collect();
                    x = slide(&aim, sw * 0.16, 520.0);
                }
                _ => {}
            }
            if let (Some(plan), Kind::Split, true) = (before, scene.kind, p.camera != Camera::Fixed) {
                let k = if p.camera == Camera::Person { 0.3 } else { 0.1 };
                if let Some(old) = plan.panels.get(i) {
                    x = join(&old.cx, x, sw * k);
                    y = join(&old.cy, y, sh * k);
                }
            }
            panels.push(Placed { x: p.x, y: p.y, w: p.w, h: p.h, sw, sh, cx: x, cy: y, from: p.from, to: p.to });
        }
        let face = scene.person.as_ref().map(|p| FacePlace { x: median(&p.x), y: median(&p.y), h: p.h });
        plans.push(Plan { from: scene.from, to: scene.to, kind: scene.kind, face, layout, panels });
    }
    Ok(plans)
}

// ---------------------------------------------------------------- filtro do ffmpeg

/// Caminho -> expressao do ffmpeg, com aceleracao suave. `shift`: tempo ja passado do plano.
fn expression(path: &CameraPath, shift: f64, scale: f64, limit: i64) -> String {
    let mut e = format!("{:.2}", path.end() * scale);
    for (t0, t1, a, b) in path.1.iter().rev() {
        let u = format!("clip((t+{shift:.3}-{t0:.3})/{:.3},0,1)", t1 - t0);
        e = format!("if(lt(t+{shift:.3},{t1:.3}),{:.2}+{:.2}*{u}*{u}*(3-2*{u}),{e})", a * scale, (b - a) * scale);
    }
    format!("'min(max({e},0),{limit})'")
}

/// Grafo do ffmpeg para o pedaco [start, end] do trecho, no tamanho final vezes `r`.
pub fn filter(plans: &[Plan], start: f64, end: f64, r: f64, fps: Option<u32>, wide: bool) -> String {
    let (out_w, out_h) = size(wide);
    let small = if wide { "scale=480:270" } else { "scale=-2:480,crop=270:480" };
    let plans: Vec<&Plan> = plans.iter().filter(|p| p.to > start + 0.05 && p.from < end - 0.05).collect();
    let even = |v: f64| even(v) as i64;
    let (lx, ly) = (even(out_w * r), even(out_h * r));
    let last = plans.len().saturating_sub(1);
    let rate = fps.map(|f| format!("fps={f},")).unwrap_or_default();
    let names = |prefix: &str, n: usize| (0..n).map(|i| format!("[{prefix}{i}]")).collect::<String>();
    let mut g = vec![format!("[0:v]{rate}scale={W}:{H}:flags=lanczos,format=yuv444p,split={}{}", plans.len(), names("s", plans.len()))];
    for (i, plan) in plans.iter().enumerate() {
        let a = if i > 0 { plan.from.max(start) } else { start };
        let b = if i < last { plan.to.min(end) } else { end };
        let shift = a - plan.from;
        // O que fica escondido nao e processado: nada abaixo de um quadro de tela cheia, nem fundo sob uma pilha completa.
        let shown: Vec<&Placed> = plan.panels.iter().filter(|p| p.appears(a, b)).collect();
        let covering = shown.iter().rposition(|p| p.w == out_w && p.h == out_h && p.always(a, b));
        let panels = &shown[covering.unwrap_or(0)..];
        let n = panels.len();
        let mut pile: Vec<usize> = (0..n).collect();
        pile.sort_by(|&a, &b| panels[a].y.total_cmp(&panels[b].y));
        let mut next = 0.0;
        let stacked = n > 1 && pile.iter().all(|&j| {
            let fits = panels[j].w == out_w && panels[j].y == next && panels[j].always(a, b);
            next += panels[j].h;
            fits
        }) && next == out_h;
        let with_background = covering.is_none() && !stacked;
        let parts = n + with_background as usize;
        g.push(format!("[s{i}]trim={a:.4}:{b:.4},setpts=PTS-STARTPTS,split={parts}{}", names(&format!("e{i}_"), parts)));
        if with_background {
            g.push(match plan.layout.background.strip_prefix('#') {
                None => format!("[e{i}_{n}]{small},gblur=sigma=14,eq=brightness=-0.12,scale={lx}:{ly},format=yuv444p[t{i}_0]"),
                Some(color) => format!("[e{i}_{n}]scale=16:16:flags=neighbor,scale={lx}:{ly}:flags=neighbor,drawbox=c=0x{color}:t=fill[t{i}_0]"),
            });
        }
        for (j, p) in panels.iter().enumerate() {
            let (w, h, e) = (even(p.w * r), even(p.h * r), p.w * r / p.sw);
            // Recorta antes de ampliar: so a area por onde a camera passa.
            let region = |path: &CameraPath, size: f64, limit: f64, target: i64| {
                let low = path.stops().fold(f64::MAX, f64::min);
                let high = path.stops().fold(f64::MIN, f64::max);
                let from = (low.floor() - 2.0).max(0.0);
                let span = ((high + size).ceil() + 2.0).min(limit) - from;
                (from, span, even(span * e).max(target))
            };
            let (ox, tx, ex) = region(&p.cx, p.sw, W, w);
            let (oy, ty, ey) = region(&p.cy, p.sh, H, h);
            g.push(format!(
                "[e{i}_{j}]crop={tx}:{ty}:{ox}:{oy}:exact=1,scale={ex}:{ey}:flags=lanczos,crop={w}:{h}:{}:{}[q{i}_{j}]",
                expression(&p.cx.minus(ox), shift, e, ex - w),
                expression(&p.cy.minus(oy), shift, e, ey - h)
            ));
            if stacked {
                continue;
            }
            if j == 0 && !with_background {
                g.push(format!("[q{i}_0]null[t{i}_1]"));
                continue;
            }
            // Entra e sai na hora marcada; `t` conta a partir do comeco deste pedaco.
            let when = if p.always(a, b) { String::new() } else { format!(":enable='gte(t,{:.4})*lt(t,{:.4})'", p.from.unwrap_or(a) - a, p.to.unwrap_or(b + 1.0) - a) };
            g.push(format!("[t{i}_{j}][q{i}_{j}]overlay={}:{}:format=yuv444:shortest=1{when}[t{i}_{}]", even(p.x * r), even(p.y * r), j + 1));
        }
        if stacked {
            g.push(format!("{}vstack=inputs={n}[t{i}_{n}]", pile.iter().map(|j| format!("[q{i}_{j}]")).collect::<String>()));
        }
        g.push(format!("[t{i}_{n}]setsar=1[z{i}]"));
    }
    g.push(format!("{}concat=n={}:v=1:a=0,format=yuv420p[v]", names("z", plans.len()), plans.len()));
    g.join(";\n")
}
