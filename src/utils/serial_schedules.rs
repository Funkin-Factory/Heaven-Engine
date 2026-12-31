//! Runs the systems of a frame one after another instead of handing each to a thread pool.
//!
//! A frame has several hundred systems and nearly all of them take a few microseconds, less than
//! it costs to queue one, wake a thread for it and wait for its result. Bevy's default spreads them
//! over every core: it spent most of the CPU time of a song on that, and woke so many threads that
//! frames came late even at 60 FPS. The game and the renderer still work in parallel with each
//! other, loops over many entities (`par_iter`) still use every core, and so do asset loading and
//! other background tasks.
//!
//! The order between systems is the one they declare, as before. Those that declare none now always
//! run in the same order.

use bevy::ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};
use bevy::prelude::*;
use bevy::render::RenderApp;

pub struct SerialSchedulesPlugin;

impl Plugin for SerialSchedulesPlugin {
    fn build(&self, app: &mut App) {
        let main = app.main_mut();
        run_serially(main, First);
        run_serially(main, PreUpdate);
        run_serially(main, Update);
        run_serially(main, PostUpdate);
        run_serially(main, Last);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            // Apple's systems want the window surface made on the main thread, which only Bevy's
            // default executor reaches from the render thread.
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            run_serially(render_app, bevy::render::Render);
            run_serially(render_app, bevy::render::renderer::RenderGraph);
            run_serially(render_app, bevy::core_pipeline::schedule::Core2d);
        }
    }
}

fn run_serially(app: &mut SubApp, schedule: impl ScheduleLabel) {
    app.edit_schedule(schedule, |schedule| {
        schedule.set_executor(SingleThreadedExecutor::new());
    });
}
