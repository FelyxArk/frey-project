use super::frame::*;
use super::*;

fn person(n: usize, x: f64, h: f64) -> Person {
    Person { x: vec![x; n], y: vec![700.0; n], h }
}

fn scene(from: f64, to: f64, kind: Kind, person: Option<Person>) -> Scene {
    let rows = ((to - from) * 5.0) as usize;
    Scene { from, to, kind, person, rows, game: vec![vec![1.0 / 640.0; 640]; rows] }
}

fn panel(x: f64, y: f64, w: f64, h: f64, camera: Camera) -> Panel {
    Panel { role: Role::Extra, x, y, w, h, camera, sx: 960.0, sy: 540.0, sw: 900.0 }
}

#[test]
fn so_aceita_links_de_video_do_youtube() {
    for url in ["https://www.youtube.com/watch?v=abc_DEF-123", "youtu.be/abc_DEF-123?t=3", "https://youtube.com/live/abc_DEF-123?si=x", "https://m.youtube.com/watch?app=x&v=abc_DEF-123&t=1"] {
        assert_eq!(video_id(url).as_deref(), Some("abc_DEF-123"), "{url}");
    }
    for url in ["https://www.twitch.tv/videos/123", "https://exemplo.com/watch?v=abc_DEF-123", "https://www.youtube.com/@canal", "", "https://www.youtube.com/watch?v=curto"] {
        assert_eq!(video_id(url), None, "{url}");
    }
    assert!(!valid_id("../../nada") && !valid_id("..\\..\\..\\ab") && valid_id("abc_DEF-123"));
}

#[test]
fn layout_estranho_e_corrigido_sem_esticar() {
    let mut odd = Layout { background: "#12345".into(), panels: vec![panel(5000.0, -30.0, 3000.0, 10.0, Camera::Fixed)] };
    let clean_one = clean(&odd).unwrap();
    assert_eq!(clean_one.background, "blur");
    let p = &clean_one.panels[0];
    assert_eq!((p.x, p.y, p.w, p.h), (0.0, 0.0, 1080.0, 80.0));
    assert!(p.sw * p.h / p.w <= 1080.0);
    odd.panels[0].sx = f64::NAN;
    assert!(clean(&odd).is_err());
    assert!(clean(&Layout { background: "blur".into(), panels: vec![] }).is_err());
    // Quadro em pe do tamanho da tela inteira: a altura do recorte arredonda um fio acima de 1080.
    for h in (80..=1920).step_by(2) {
        clean(&Layout { background: "blur".into(), panels: vec![Panel { sw: 1920.0, ..panel(0.0, 0.0, 1080.0, h as f64, Camera::Game) }] }).unwrap();
    }
}

#[test]
fn camera_segue_a_pessoa_e_para_quando_ela_para() {
    let mut p = person(100, 500.0, 400.0);
    p.x[50..].fill(1400.0);
    let plans = resolve(&[scene(0.0, 20.0, Kind::Follow, Some(p))], &HashMap::new()).unwrap();
    let path = &plans[0].panels[0].cx;
    assert_eq!(path.1.len(), 1);
    assert!((9.0..11.0).contains(&path.1[0].0));
    assert!((path.1[0].3 - (1400.0 - 607.5 / 2.0)).abs() < 1.0);
}

#[test]
fn automatico_divide_a_tela_e_empilha_sem_fundo() {
    let plans = resolve(&[scene(0.0, 10.0, Kind::Split, Some(person(50, 1600.0, 150.0)))], &HashMap::new()).unwrap();
    assert_eq!(plans[0].panels.len(), 2);
    let graph = filter(&plans, 1.0, 9.0, 1.0, None);
    assert!(graph.contains("vstack=inputs=2") && !graph.contains("gblur"), "{graph}");
}

#[test]
fn cenas_vao_e_voltam_do_disco() {
    let dir = std::env::temp_dir().join(format!("frey-clips-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scenes = vec![scene(0.0, 4.0, Kind::Split, Some(person(20, 300.0, 120.0))), scene(4.0, 7.0, Kind::Full, None)];
    save_scenes(&scenes, &dir.join("01.json")).unwrap();
    assert_eq!(load_scenes(&dir.join("01.json")).unwrap(), scenes);
    std::fs::write(dir.join("01.game"), [0u8; 8]).unwrap();
    assert!(load_scenes(&dir.join("01.json")).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cortes_muito_perto_das_pontas_ou_entre_si_nao_contam() {
    let log = "x lavfi.scd.score: 20 lavfi.scd.time: 0.5\n lavfi.scd.time: 5.2\nlavfi.scd.time: 5.9\nlavfi.scd.time: 9.5";
    assert_eq!(cut_times(log, 10.0), vec![0.0, 5.2, 10.0]);
}

#[test]
fn o_primeiro_erro_para_a_fila_e_cancelar_tambem() {
    let cancel = AtomicBool::new(false);
    let items: Vec<usize> = (0..20).collect();
    assert_eq!(in_parallel(&items, 3, &cancel, |i| Ok(i * 2)).unwrap(), (0..20).map(|i| i * 2).collect::<Vec<_>>());
    let failed = in_parallel(&items, 1, &cancel, |i| if *i == 3 { Err(Error::Message("x".into())) } else { Ok(()) });
    assert_eq!(failed.err(), Some(Error::Message("x".into())));
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(in_parallel(&items, 3, &cancel, |_| Ok(())).err(), Some(Error::Cancelled));
}

#[test]
fn nome_do_clipe_vale_no_windows() {
    assert_eq!(clip_name("Live: \"jogo\" / teste?", 3725.9), format!("{} - 1h02m05", crate::models::clean_segment("Live: \"jogo\" / teste?")));
}

// ---- Conferencia com uma live real, fora do repositorio: FREY_CLIPS_GOLDEN aponta para os valores do prototipo.

fn golden() -> PathBuf {
    PathBuf::from(std::env::var_os("FREY_CLIPS_GOLDEN").expect("FREY_CLIPS_GOLDEN"))
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

fn golden_scenes(json: &Value) -> Vec<Scene> {
    let list = |v: &Value| v.as_array().unwrap().iter().map(number).collect::<Vec<_>>();
    json["cenas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let game: Vec<Vec<f32>> = c["jogo"].as_array().unwrap().iter().map(|r| list(r).iter().map(|v| *v as f32).collect()).collect();
            let kind = match c["tipo"].as_str().unwrap() { "dividido" => Kind::Split, "segue" => Kind::Follow, _ => Kind::Full };
            let person = c["pessoa"].as_object().map(|p| Person { x: list(&p["x"]), y: list(&p["y"]), h: number(&p["h"]) });
            Scene { from: number(&c["de"]), to: number(&c["ate"]), kind, person, rows: game.len(), game }
        })
        .collect()
}

fn golden_layouts(json: &Value) -> Layouts {
    let text = json.to_string();
    let swaps = [("dividido", "split"), ("segue", "follow"), ("inteiro", "full"), ("fundo", "background"), ("quadros", "panels"), ("desfoque", "blur"), ("fixa", "fixed"), ("pessoa", "person"), ("jogo", "game")];
    let text = swaps.iter().fold(text, |t, (a, b)| t.replace(&format!("\"{a}\""), &format!("\"{b}\"")));
    serde_json::from_str(&text).unwrap()
}

fn golden_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(golden()).unwrap().map(|e| e.unwrap().path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("cena-")).collect();
    files.sort();
    files
}

#[test]
#[ignore = "precisa dos valores do prototipo"]
fn golden_enquadramento_igual() {
    let (mut same, mut all) = (0, 0);
    for file in golden_files() {
        let json: Value = read_json(&file).unwrap();
        let (scenes, seconds) = (golden_scenes(&json), number(&json["dur"]));
        for case in json["casos"].as_array().unwrap() {
            let plans = resolve(&scenes, &golden_layouts(&case["layouts"])).unwrap();
            for (key, ours) in [("filtro", filter(&plans, 12.05, seconds - 12.3, 1.0, None)), ("filtro_r", filter(&plans, 3.0, 20.5, 0.5, Some(30)))] {
                all += 1;
                if case[key].as_str().unwrap() == ours {
                    same += 1;
                } else {
                    println!("{} {key} difere\n  py {}\n  rs {ours}", file.display(), case[key].as_str().unwrap());
                }
            }
        }
    }
    println!("{same} de {all} filtros identicos");
    assert_eq!(same, all);
}

#[test]
#[ignore = "precisa dos valores do prototipo"]
fn golden_analise_igual() {
    let files = golden_files();
    let cancel = AtomicBool::new(false);
    let report = in_parallel(&files, 3, &cancel, |file| {
        let json: Value = read_json(file).unwrap();
        let (theirs, seconds) = (golden_scenes(&json), number(&json["dur"]));
        let ours = read_section(Path::new(json["mp4"].as_str().unwrap()), seconds, &cancel)?;
        let mut line = format!("{}:", file.file_name().unwrap().to_string_lossy());
        let mut worst = 0.0f64;
        assert_eq!(ours.len(), theirs.len(), "{line}");
        for (a, b) in ours.iter().zip(&theirs) {
            assert_eq!((a.kind, a.rows, a.from), (b.kind, b.rows, b.from), "{line}");
            if let (Some(p), Some(q)) = (&a.person, &b.person) {
                let far = p.x.iter().zip(&q.x).chain(p.y.iter().zip(&q.y)).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
                worst = worst.max(far);
                line += &format!(" {:?} pessoa ate {far:.1}px altura {:.1}/{:.1}", a.kind, p.h, q.h);
            }
        }
        let cameras = |scenes: &[Scene]| resolve(scenes, &HashMap::new()).unwrap().into_iter().flat_map(|p| p.panels.into_iter().flat_map(|q| [q.cx, q.cy])).collect::<Vec<_>>();
        for (a, b) in cameras(&ours).iter().zip(&cameras(&theirs)) {
            line += &format!(" | {} x {} movimentos, partida {:.0} x {:.0}", a.1.len(), b.1.len(), a.0, b.0);
        }
        Ok((line, worst))
    })
    .unwrap();
    for (line, _) in &report {
        println!("{line}");
    }
    assert!(report.iter().all(|r| r.1 < 60.0));
}

#[test]
#[ignore = "precisa dos valores do prototipo"]
fn golden_momentos_iguais() {
    let live = golden().join("live");
    let info: Value = read_json(&live.join("info.json")).unwrap();
    let mut ffmpeg = tools::tool("ffmpeg").unwrap();
    ffmpeg.args(["-nostdin", "-v", "error", "-i"]).arg(live.join("proxy.mp4")).args(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"]);
    let (volume, _) = tools::run(&mut ffmpeg, &AtomicBool::new(false), |out| moments::read_volume(BufReader::new(out)).unwrap()).unwrap();
    let chat = moments::read_chat(BufReader::new(std::fs::File::open(live.join("chat.live_chat.json")).unwrap()).lines().map_while(Result::ok));
    let words = moments::read_captions(&read_json(&live.join("cap.pt-orig.json3")).unwrap());
    let replays: Vec<_> = info["heatmap"].as_array().unwrap().iter().map(|h| (number(&h["start_time"]), number(&h["end_time"]), number(&h["value"]))).collect();
    let found = moments::find(&volume, &words, &chat, &replays, 12).unwrap();
    assert_eq!((chat.len(), words.len(), found.chat_delay), (8983, 20732, 23));
    let theirs: Value = read_json(&golden().join("candidatos-original.json")).unwrap();
    for (a, b) in found.moments.iter().zip(theirs["candidatos"].as_array().unwrap()) {
        println!("{:7.2}-{:7.2} pico {} nota {} | {:7.2}-{:7.2} pico {} nota {} {:?}", a.start, a.end, a.peak, a.score, number(&b["inicio"]), number(&b["fim"]), b["pico"], b["nota"], a.why);
        assert!((a.start - number(&b["inicio"])).abs() < 0.2 && (a.end - number(&b["fim"])).abs() < 0.2);
        assert_eq!(a.speech, b["fala"].as_str().unwrap());
    }
}

#[test]
fn legenda_e_a_do_idioma_falado_e_nao_a_da_dublagem() {
    let pick = |json: serde_json::Value| caption_language(&json);
    let automatic = |keys: &[&str]| serde_json::Value::Object(keys.iter().map(|k| (k.to_string(), serde_json::json!([]))).collect());
    assert_eq!(pick(serde_json::json!({"language": "pt-BR", "automatic_captions": automatic(&["es-US-orig", "pt-orig", "pt"])})).as_deref(), Some("pt-orig"));
    assert_eq!(pick(serde_json::json!({"language": "ja", "automatic_captions": automatic(&["ja", "en"])})).as_deref(), Some("ja"));
    assert_eq!(pick(serde_json::json!({"language": null, "automatic_captions": automatic(&["pt-orig", "en"])})).as_deref(), Some("pt-orig"));
    assert_eq!(pick(serde_json::json!({"language": "pt", "subtitles": automatic(&["pt"])})).as_deref(), Some("pt"));
    assert_eq!(pick(serde_json::json!({"language": "pt"})), None);
}
