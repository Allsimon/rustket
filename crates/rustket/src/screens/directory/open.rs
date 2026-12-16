//! Opening a room found outside the sidebar (directory, quick switcher, new
//! rooms): the rules and requests are the core's ([`rustket_core::open`]);
//! this is the glue that opens the room in the app.

use rustket_core::Workspace;
pub use rustket_core::open::{Opened, Target, apply, local, local_dm, resolve};

use crate::component::{Action, Ctx, Effect};
use crate::error::Res;

/// Opens `target`: right away when the workspace has it, else after fetching
/// it (`map` wraps the result; feed it back to [`finish`]).
pub fn open<M: Send + 'static>(
    ctx: &Ctx<'_>,
    target: Target,
    map: impl FnOnce(Res<Opened>) -> M + Send + 'static,
) -> Action<M> {
    if let Some(rid) = local(ctx.workspace, &target) {
        return Action::effect(Effect::OpenRoom(rid));
    }
    Action::task(ctx.rest_task(move |rest| resolve(rest, target), map))
}

/// Applies a fetched room and asks the app to open it.
pub fn finish<M>(ws: &mut Workspace, r: Res<Opened>) -> std::result::Result<Action<M>, String> {
    match r {
        Ok(o) => {
            let rid = apply(ws, o);
            Ok(Action::effect(Effect::OpenRoom(rid)))
        }
        Err(e) => Err(e.user_text()),
    }
}
