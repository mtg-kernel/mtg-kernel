use super::*;
use crate::gpu_exact_v1::{load_or_compile_v1, DeviceIdentityV1};
use cudarc::driver::{
    CudaContext, CudaFunction, CudaSlice, CudaStream, LaunchConfig, PushKernelArg,
};

const SOURCE: &str = concat!(
    "#define MTG_HIDDEN 128\n",
    include_str!("../../gpu_exact_v1/tanh.cuh"),
    "\n",
    include_str!("../../gpu_exact_v1/net8_forward.cu"),
    "\n",
    include_str!("wide_dense.cu"),
);

struct Weights {
    weight: CudaSlice<f32>,
    bias: CudaSlice<f32>,
}

pub(super) struct DenseDevice {
    pub(super) identity: DeviceIdentityV1,
    stream: Arc<CudaStream>,
    dense: CudaFunction,
    layers: Vec<[Weights; 2]>,
}

impl DenseDevice {
    pub(super) fn open(ordinal: usize, model: &NativePolicyValueNetWideV1) -> Result<Self, String> {
        // The service thread owns this context. Sleep on blocking D2H copies.
        let ctx = CudaContext::new_non_primary(
            ordinal,
            cudarc::driver::sys::CUctx_flags::CU_CTX_SCHED_BLOCKING_SYNC as u32,
        )
        .map_err(|e| e.to_string())?;
        let stream = ctx.default_stream();
        let options = vec![
            "--fmad=false".into(),
            "--ftz=false".into(),
            "--prec-div=true".into(),
            "--prec-sqrt=true".into(),
        ];
        let identity = DeviceIdentityV1::for_program(
            ordinal,
            ctx.name().map_err(|e| e.to_string())?,
            ctx.compute_capability().map_err(|e| e.to_string())?,
            "mtg-wide-flat-v4-layer-batch-v1",
            SOURCE,
            &options,
        )?;
        let ptx = load_or_compile_v1(&identity, SOURCE, &options)?;
        let dense = ctx
            .load_module(ptx)
            .and_then(|m| m.load_function("wide_dense"))
            .map_err(|e| e.to_string())?;
        let upload = |linear: &LinearV1| -> Result<Weights, String> {
            Ok(Weights {
                weight: stream
                    .clone_htod(&linear.weight_t)
                    .map_err(|e| e.to_string())?,
                bias: stream.clone_htod(&linear.bias).map_err(|e| e.to_string())?,
            })
        };
        let mut layers = Vec::new();
        for stage in [
            WideEncoder::Object,
            WideEncoder::Edge,
            WideEncoder::Node,
            WideEncoder::State,
            WideEncoder::ActionRef,
            WideEncoder::Action,
        ] {
            let encoder = stage.encoder(model);
            layers.push([upload(&encoder.first)?, upload(&encoder.second)?]);
        }
        Ok(Self {
            identity,
            stream,
            dense,
            layers,
        })
    }

    pub(super) fn encode(
        &self,
        stage: WideEncoder,
        encoder: &TwoLayerTanhWideV1,
        input: &[f32],
        rows: usize,
        math: TrainingMathV1,
    ) -> Reply {
        let weights = &self.layers[stage as usize];
        let hidden = self.linear(&weights[0], input, rows, encoder.first.input_dim, math)?;
        self.linear(&weights[1], &hidden, rows, W_HIDDEN_DIM_V1, math)
    }

    fn linear(
        &self,
        weights: &Weights,
        input: &[f32],
        rows: usize,
        width: usize,
        math: TrainingMathV1,
    ) -> Reply {
        let count = u32::try_from(rows * W_HIDDEN_DIM_V1).map_err(|e| e.to_string())?;
        let device_input = self.stream.clone_htod(input).map_err(|e| e.to_string())?;
        let mut output = self
            .stream
            .alloc_zeros::<f32>(count as usize)
            .map_err(|e| e.to_string())?;
        let width = width as u32;
        let mut launch = self.stream.launch_builder(&self.dense);
        launch
            .arg(&device_input)
            .arg(&weights.weight)
            .arg(&weights.bias)
            .arg(&width)
            .arg(&mut output);
        // SAFETY: validated, packed rows cover count/128 inputs of width floats.
        // The uploaded weights have shape [width,128] and bias has 128 values.
        let config = LaunchConfig {
            grid_dim: (rows as u32, 1, 1),
            block_dim: (128, 1, 1),
            shared_mem_bytes: 0,
        };
        unsafe { launch.launch(config) }.map_err(|e| e.to_string())?;
        let mut host = self.stream.clone_dtoh(&output).map_err(|e| e.to_string())?;
        self.stream.synchronize().map_err(|e| e.to_string())?;
        math.tanh_in_place_v1(&mut host);
        Ok(host)
    }
}
