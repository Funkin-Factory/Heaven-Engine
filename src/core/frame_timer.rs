//! What sets the pace of a frame, measured only while something asks for it (`ui::fps_warning`):
//! how long the GPU works, and how long the game waits for the screen to take its images. A
//! computer at its limit and an outside FPS cap look alike from the frame rate alone.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Instant;

use bevy::prelude::*;
use bevy::render::render_resource::{BufferDescriptor, BufferUsages, CommandEncoderDescriptor};
use bevy::render::renderer::{
    PendingCommandBuffers, RenderDevice, RenderGraph, RenderGraphSystems, RenderQueue,
};
use bevy::render::view::{create_surfaces, prepare_windows};
use bevy::render::{Render, RenderApp, RenderSystems};

/// Two timestamps of eight bytes.
const TIMESTAMP_BYTES: u64 = 16;

/// Shared by the main and the render world.
#[derive(Resource, Clone, Default)]
pub(crate) struct FrameTimer(Arc<Shared>);

#[derive(Default)]
struct Shared {
    wanted: AtomicBool,
    /// Latest GPU time not read yet, in nanoseconds; zero when there is none.
    gpu_nanos: AtomicU64,
    /// Waiting time not read yet, in nanoseconds.
    waited_nanos: AtomicU64,
}

impl FrameTimer {
    pub(crate) fn set_wanted(&self, wanted: bool) {
        self.0.wanted.store(wanted, Ordering::Relaxed);
        if !wanted {
            self.0.gpu_nanos.store(0, Ordering::Relaxed);
            self.0.waited_nanos.store(0, Ordering::Relaxed);
        }
    }

    /// What was measured since the last call.
    pub(crate) fn take(&self) -> FrameWork {
        let gpu = self.0.gpu_nanos.swap(0, Ordering::Relaxed);
        let waited = self.0.waited_nanos.swap(0, Ordering::Relaxed);
        FrameWork {
            gpu_seconds: (gpu > 0).then(|| gpu as f64 / 1e9),
            waited_seconds: waited as f64 / 1e9,
        }
    }

    fn add_wait(&self, since: Option<Instant>) {
        if let Some(since) = since
            && self.0.wanted.load(Ordering::Relaxed)
        {
            let nanos = since.elapsed().as_nanos() as u64;
            self.0.waited_nanos.fetch_add(nanos, Ordering::Relaxed);
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct FrameWork {
    /// Seconds the GPU worked on a recent frame. `None` until a new frame is measured, and always
    /// on devices without timestamp queries.
    pub(crate) gpu_seconds: Option<f64>,
    /// Seconds spent getting an image from the screen and handing it back.
    pub(crate) waited_seconds: f64,
}

/// When the wait being measured began.
#[derive(Resource, Default)]
struct WaitStart(Option<Instant>);

pub(crate) struct FrameTimerPlugin;

impl Plugin for FrameTimerPlugin {
    fn build(&self, app: &mut App) {
        let timer = FrameTimer::default();
        app.insert_resource(timer.clone());
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .insert_resource(timer)
                .init_resource::<FrameQuery>()
                .init_resource::<WaitStart>()
                .add_systems(
                    Render,
                    (
                        start_wait
                            .in_set(RenderSystems::PrepareViews)
                            .after(create_surfaces)
                            .before(prepare_windows),
                        end_wait
                            .in_set(RenderSystems::PrepareViews)
                            .after(prepare_windows),
                        // The images are presented at the end of the render set.
                        end_wait.in_set(RenderSystems::Cleanup),
                    ),
                )
                .add_systems(
                    RenderGraph,
                    (
                        begin_frame.in_set(RenderGraphSystems::Begin),
                        end_frame
                            .after(RenderGraphSystems::Render)
                            .before(RenderGraphSystems::Submit),
                        (read_back, start_wait)
                            .chain()
                            .in_set(RenderGraphSystems::Finish),
                    ),
                );
        }
    }
}

fn start_wait(mut start: ResMut<WaitStart>) {
    start.0 = Some(Instant::now());
}

fn end_wait(timer: Res<FrameTimer>, mut start: ResMut<WaitStart>) {
    timer.add_wait(start.0.take());
}

/// Completion crosses from the wgpu callback to the render thread.
#[derive(Default)]
pub(crate) struct Mapping(AtomicU8);

impl Mapping {
    pub(crate) fn finish(&self, success: bool) {
        self.0.store(if success { 1 } else { 2 }, Ordering::Release);
    }

    pub(crate) fn take(&self) -> Option<bool> {
        match self.0.swap(0, Ordering::Acquire) {
            0 => None,
            1 => Some(true),
            _ => Some(false),
        }
    }
}

struct Queries {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: wgpu::Buffer,
    mapping: Arc<Mapping>,
}

#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    /// The first timestamp is in this frame's commands.
    Begun,
    /// Both are.
    Ended,
    /// Waiting for the GPU to finish and the result to be readable.
    Reading,
}

/// One measurement at a time.
#[derive(Resource, Default)]
struct FrameQuery {
    queries: Option<Queries>,
    stage: Stage,
}

fn create_queries(device: &wgpu::Device) -> Option<Queries> {
    if !device
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS)
    {
        return None;
    }
    let buffer = |label, usage| {
        device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size: TIMESTAMP_BYTES,
            usage,
            mapped_at_creation: false,
        })
    };
    Some(Queries {
        set: device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("frame_timer"),
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        }),
        resolve: buffer(
            "frame_timer_resolve",
            BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
        ),
        readback: buffer(
            "frame_timer_readback",
            BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        ),
        mapping: Arc::default(),
    })
}

/// Collects the previous measurement and starts the next one. Both timestamps go into the frame's
/// own submission, so waiting for the screen to release an image is not counted as work.
fn begin_frame(
    timer: Res<FrameTimer>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut query: ResMut<FrameQuery>,
    mut pending: ResMut<PendingCommandBuffers>,
) {
    let query = &mut *query;
    if let (Stage::Reading, Some(queries)) = (&query.stage, &query.queries) {
        match queries.mapping.take() {
            None => return,
            Some(false) => {
                // A failed map has no range to unmap. Recreate the buffers on demand.
                query.queries = None;
                query.stage = Stage::Idle;
                return;
            }
            Some(true) => {}
        }
        let nanos = queries
            .readback
            .slice(..)
            .get_mapped_range()
            .ok()
            .and_then(|bytes| elapsed_nanos(&bytes, queue.get_timestamp_period()));
        queries.readback.unmap();
        query.stage = Stage::Idle;
        if let Some(nanos) = nanos {
            timer.0.gpu_nanos.store(nanos, Ordering::Relaxed);
        }
    }
    if query.stage != Stage::Idle || !timer.0.wanted.load(Ordering::Relaxed) {
        return;
    }
    if query.queries.is_none() {
        query.queries = create_queries(device.wgpu_device());
    }
    let Some(queries) = &query.queries else {
        return;
    };
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
    encoder.write_timestamp(&queries.set, 0);
    pending.push_encoder(encoder, "frame_timer_begin");
    query.stage = Stage::Begun;
}

fn end_frame(
    device: Res<RenderDevice>,
    mut query: ResMut<FrameQuery>,
    mut pending: ResMut<PendingCommandBuffers>,
) {
    if query.stage != Stage::Begun {
        return;
    }
    if let Some(queries) = &query.queries {
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor::default());
        encoder.write_timestamp(&queries.set, 1);
        encoder.resolve_query_set(&queries.set, 0..2, &queries.resolve, 0);
        encoder.copy_buffer_to_buffer(&queries.resolve, 0, &queries.readback, 0, TIMESTAMP_BYTES);
        pending.push_encoder(encoder, "frame_timer_end");
        query.stage = Stage::Ended;
    }
}

fn read_back(mut query: ResMut<FrameQuery>) {
    if query.stage != Stage::Ended {
        return;
    }
    if let Some(queries) = &query.queries {
        let mapping = queries.mapping.clone();
        queries
            .readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                mapping.finish(result.is_ok())
            });
        query.stage = Stage::Reading;
    }
}

/// `None` for a reading that makes no sense, such as timestamps out of order.
pub(crate) fn elapsed_nanos(bytes: &[u8], nanos_per_tick: f32) -> Option<u64> {
    let stamp = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?));
    let ticks = stamp(8)?.checked_sub(stamp(0)?)?;
    let nanos = ticks as f64 * f64::from(nanos_per_tick);
    (nanos > 0.0 && nanos < 1e10).then_some(nanos as u64)
}
