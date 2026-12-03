//! Order lossy moves relative to reliable input. Only negotiated native sessions
//! add this metadata; other peers continue to use the original control packets.
use nexdesk_media::ControlPipe;

use crate::control::{Action, ActionKind, ControlMessage, PointerOrder};

#[derive(Default)]
pub struct PointerSender {
    sequence: u64,
    ordered: u64,
    position: Option<(u64, u32)>,
}

impl PointerSender {
    pub fn send(
        &mut self,
        action: Action,
        control: &ControlPipe,
        pointer: Option<&ControlPipe>,
    ) -> bool {
        let Some(pointer) = pointer else {
            return control.send(&ControlMessage::Action(action).pack());
        };
        self.route(action, pointer.is_open(), |unordered, action| {
            let channel = if unordered { pointer } else { control };
            channel.send(&ControlMessage::Action(action).pack())
        })
    }

    fn route(
        &mut self,
        mut action: Action,
        open: bool,
        mut send: impl FnMut(bool, Action) -> bool,
    ) -> bool {
        let kind = action.kind();
        if matches!(kind, ActionKind::Move | ActionKind::Button) {
            self.position = Some((action.generation, (action.x as u32) << 16 | action.y as u32));
        } else if matches!(kind, ActionKind::Release | ActionKind::Select) {
            self.position = None;
        }
        self.sequence += 1;
        action.pointer = Some(PointerOrder {
            sequence: self.sequence,
            after: self.ordered,
            wheel_position: self
                .position
                .filter(|(generation, _)| {
                    kind == ActionKind::Wheel && *generation == action.generation
                })
                .map(|(_, xy)| xy),
        });
        if kind == ActionKind::Move && open && send(true, action.clone()) {
            return true;
        }
        if !send(false, action) {
            return false;
        }
        self.ordered = self.sequence;
        true
    }
}

#[derive(Default)]
pub struct PointerReceiver {
    ordered: u64,
    last_move: u64,
    pending: Option<Action>,
}

impl PointerReceiver {
    /// Never dispatch a click, key or release received on the lossy stream.
    pub fn motion(&mut self, action: Action) -> Option<Action> {
        let stamp = action.pointer?;
        if action.kind() != ActionKind::Move
            || stamp.sequence <= stamp.after
            || stamp.sequence <= self.last_move
            || stamp.after < self.ordered
        {
            return None;
        }
        if stamp.after == self.ordered {
            self.last_move = stamp.sequence;
            return Some(action);
        }
        if self
            .pending
            .as_ref()
            .and_then(|a| a.pointer)
            .is_none_or(|old| old.sequence < stamp.sequence)
        {
            self.pending = Some(action);
        }
        None
    }

    /// Apply the reliable action first, then the latest motion waiting for it.
    pub fn after_ordered(&mut self, action: &Action) -> Option<Action> {
        let stamp = action.pointer?;
        self.ordered = self.ordered.max(stamp.sequence);
        if self
            .pending
            .as_ref()
            .and_then(|a| a.pointer)
            .is_some_and(|p| p.after <= self.ordered)
        {
            let pending = self.pending.take()?;
            return self.motion(pending);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dispatch(sender: &mut PointerSender, kind: ActionKind, open: bool) -> (bool, Action) {
        let mut packet = None;
        let action = Action {
            generation: 7,
            x: 10,
            y: 20,
            code: 1,
            ..Action::simple(kind)
        };
        assert!(sender.route(action, open, |unordered, a| {
            let Some(ControlMessage::Action(decoded)) =
                ControlMessage::unpack(&ControlMessage::Action(a).pack())
            else {
                return false;
            };
            packet = Some((unordered, decoded));
            true
        }));
        packet.unwrap()
    }

    #[test]
    fn late_moves_cannot_reverse_clicks_and_early_drags_wait_for_button_down() {
        let mut sender = PointerSender::default();
        let (fast, before) = dispatch(&mut sender, ActionKind::Move, true);
        assert!(fast);
        let (fast, click) = dispatch(&mut sender, ActionKind::Button, true);
        assert!(!fast);
        let (_, drag) = dispatch(&mut sender, ActionKind::Move, true);
        let (_, latest) = dispatch(&mut sender, ActionKind::Move, true);
        let mut host = PointerReceiver::default();
        assert!(host.motion(latest.clone()).is_none());
        assert!(host.motion(drag.clone()).is_none());
        assert_eq!(host.after_ordered(&click), Some(latest));
        assert!(host.motion(before).is_none());
        assert!(host.motion(drag).is_none());
        assert!(host.motion(click).is_none());
        let (_, delayed) = dispatch(&mut sender, ActionKind::Move, true);
        let (fast, release) = dispatch(&mut sender, ActionKind::Release, true);
        assert!(!fast);
        assert!(host.after_ordered(&release).is_none());
        assert!(host.motion(delayed).is_none());
    }

    #[test]
    fn fallback_wheel_anchor_and_failed_barriers_preserve_order() {
        let mut sender = PointerSender::default();
        let (fast, first) = dispatch(&mut sender, ActionKind::Move, false);
        assert!(!fast);
        let mut host = PointerReceiver::default();
        host.after_ordered(&first);
        assert!(!sender.route(Action::simple(ActionKind::Release), true, |_, _| false));
        let (_, movement) = dispatch(&mut sender, ActionKind::Move, true);
        assert_eq!(host.motion(movement.clone()), Some(movement));
        let (fast, wheel) = dispatch(&mut sender, ActionKind::Wheel, true);
        assert!(!fast);
        assert_eq!(wheel.pointer.unwrap().wheel_position, Some(10 << 16 | 20));
        let mut routes = Vec::new();
        assert!(
            sender.route(Action::simple(ActionKind::Move), true, |fast, _| {
                routes.push(fast);
                !fast
            })
        );
        assert_eq!(routes, [true, false]);
        for kind in [
            ActionKind::Button,
            ActionKind::Key,
            ActionKind::Wheel,
            ActionKind::Release,
            ActionKind::Select,
        ] {
            assert!(sender.route(Action::simple(kind), true, |fast, _| !fast));
        }
        assert!(host.motion(Action::simple(ActionKind::Move)).is_none());
    }
}
