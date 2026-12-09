pub mod detect;
pub mod lexicon;
pub mod lines;
pub mod ocr;

use std::error::Error;

pub type Bbox = (u32, u32, u32, u32);

pub trait Model {
    fn run(
        &mut self,
        shape: [usize; 4],
        data: &[f32],
        output: &str,
    ) -> Result<(Vec<usize>, Vec<f32>), Box<dyn Error>>;
}

#[cfg(feature = "ort")]
impl Model for ort::session::Session {
    fn run(
        &mut self,
        shape: [usize; 4],
        data: &[f32],
        output: &str,
    ) -> Result<(Vec<usize>, Vec<f32>), Box<dyn Error>> {
        let shape = shape.map(|n| n as i64).to_vec();
        let tensor = ort::value::TensorRef::from_array_view((shape, data))?;
        let outputs = ort::session::Session::run(self, ort::inputs![tensor])?;
        let (shape, data) = outputs[output].try_extract_tensor::<f32>()?;
        Ok((shape.iter().map(|&n| n as usize).collect(), data.to_vec()))
    }
}
