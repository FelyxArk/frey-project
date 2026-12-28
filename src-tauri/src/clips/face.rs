//! Detector de rostos YuNet (OpenCV Zoo, licenca MIT) rodando em Rust puro.
//! O modelo embutido e o face_detection_yunet_2023mar.onnx, so com a entrada declarada em 640x384.

use rten::{Model, ValueOrView};
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, NdTensorView};

const MODEL: &[u8] = include_bytes!("yunet-640x384.onnx");
pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 360;
const PADDED: usize = 384; // multiplo de 32; a sobra embaixo fica preta
const SCORE: f32 = 0.7;
const OVERLAP: f32 = 0.3;
const MAX_FACES: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub score: f32,
}

pub struct Detector {
    model: Model,
    input: NdTensor<f32, 4>,
}

impl Detector {
    pub fn new() -> Result<Detector, String> {
        let model = Model::load_static_slice(MODEL).map_err(|e| e.to_string())?;
        Ok(Detector { model, input: NdTensor::zeros([1, 3, PADDED, WIDTH]) })
    }

    /// Rostos de um quadro BGR de 640x360, do mais certo para o menos certo.
    pub fn detect(&mut self, bgr: &[u8]) -> Result<Vec<Face>, String> {
        let plane = PADDED * WIDTH;
        let data = self.input.data_mut().ok_or("tensor")?;
        for (i, px) in bgr.chunks_exact(3).take(WIDTH * HEIGHT).enumerate() {
            data[i] = px[0] as f32;
            data[plane + i] = px[1] as f32;
            data[2 * plane + i] = px[2] as f32;
        }
        let node = |name: String| self.model.find_node(&name).ok_or(name);
        let mut wanted = Vec::with_capacity(9);
        for stride in [8, 16, 32] {
            for part in ["cls", "obj", "bbox"] {
                wanted.push(node(format!("{part}_{stride}"))?);
            }
        }
        let input: ValueOrView = self.input.view().into();
        let outputs = self.model.run(vec![(node("input".into())?, input)], &wanted, None).map_err(|e| e.to_string())?;
        let mut found = Vec::new();
        for (level, stride) in [8usize, 16, 32].into_iter().enumerate() {
            let take = |i: usize| -> Result<NdTensor<f32, 3>, String> { outputs[level * 3 + i].clone().try_into().map_err(|_| "saida do modelo".to_string()) };
            let (cls, obj, bbox) = (take(0)?, take(1)?, take(2)?);
            candidates(cls.view(), obj.view(), bbox.view(), stride, &mut found);
        }
        Ok(suppress(found))
    }
}

fn candidates(cls: NdTensorView<f32, 3>, obj: NdTensorView<f32, 3>, bbox: NdTensorView<f32, 3>, stride: usize, out: &mut Vec<Face>) {
    let (cols, s) = (WIDTH / stride, stride as f32);
    for i in 0..cls.size(1) {
        let score = (cls[[0, i, 0]].clamp(0.0, 1.0) * obj[[0, i, 0]].clamp(0.0, 1.0)).sqrt();
        if score < SCORE {
            continue;
        }
        let (col, row) = ((i % cols) as f32, (i / cols) as f32);
        let (w, h) = (bbox[[0, i, 2]].exp() * s, bbox[[0, i, 3]].exp() * s);
        out.push(Face { x: (col + bbox[[0, i, 0]]) * s - w / 2.0, y: (row + bbox[[0, i, 1]]) * s - h / 2.0, w, h, score });
    }
}

/// Fica so com o melhor de cada grupo de caixas sobrepostas (medidas em pixels inteiros, como o OpenCV).
fn suppress(mut faces: Vec<Face>) -> Vec<Face> {
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
    faces.truncate(MAX_FACES);
    let mut kept: Vec<Face> = Vec::new();
    for face in faces {
        if kept.iter().all(|k| overlap(k, &face) <= OVERLAP) {
            kept.push(face);
        }
    }
    kept
}

fn overlap(a: &Face, b: &Face) -> f32 {
    let (ax, ay, aw, ah) = (a.x.trunc(), a.y.trunc(), a.w.trunc(), a.h.trunc());
    let (bx, by, bw, bh) = (b.x.trunc(), b.y.trunc(), b.w.trunc(), b.h.trunc());
    let w = (ax + aw).min(bx + bw) - ax.max(bx);
    let h = (ay + ah).min(by + bh) - ay.max(by);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    w * h / (aw * ah + bw * bh - w * h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadro_preto_nao_tem_rosto_e_o_modelo_embutido_carrega() {
        let mut detector = Detector::new().unwrap();
        assert!(detector.detect(&vec![0; WIDTH * HEIGHT * 3]).unwrap().is_empty());
    }

    #[test]
    fn caixas_sobrepostas_viram_uma_so() {
        let face = |x: f32, score: f32| Face { x, y: 10.0, w: 40.0, h: 40.0, score };
        let kept = suppress(vec![face(10.0, 0.8), face(12.0, 0.9), face(200.0, 0.75)]);
        assert_eq!(kept, vec![face(12.0, 0.9), face(200.0, 0.75)]);
    }
}
