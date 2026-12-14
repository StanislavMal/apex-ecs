//! `system!` names every type it emits by its full path, so it works in a module that does not
//! import `apex_core::prelude::*`.

mod game {
    #[derive(apex_core::Component)]
    pub struct Pos(pub f32);

    pub struct Gravity(pub f32);

    pub struct Landed;

    pub struct Hits(pub u32);

    apex_core::system! {
        pub fn fall(q: (&mut Pos,), gravity: Res<Gravity>, landed: EventWriter<Landed>) {
            q.for_each_mut(|_, (mut pos,)| {
                pos.0 -= gravity.0;
                if pos.0 <= 0.0 {
                    landed.send(Landed);
                }
            });
        }
    }

    apex_core::system! {
        pub fn count(landed: EventReader<Landed>, hits: ResMut<Hits>) {
            hits.0 += landed.len() as u32;
        }
    }
}

use std::any::TypeId;

/// The resources and events a system declares, as the scheduler reads them.
fn declared<S: apex_core::AutoSystem>(_: &S) -> apex_core::AccessDescriptor {
    let resources = <S::Resources as apex_core::ResourceAccessList>::resource_accesses();
    let events = <S::Events as apex_core::EventAccessList>::event_accesses();
    resources.merge(&events)
}

#[test]
fn a_system_without_the_prelude_declares_its_resources_and_events() {
    let fall = declared(&game::fall());
    assert_eq!(fall.reads, [TypeId::of::<game::Gravity>()]);
    assert_eq!(fall.writes_event[0].0, TypeId::of::<game::Landed>());
    let count = declared(&game::count());
    assert_eq!(count.writes, [TypeId::of::<game::Hits>()]);
    assert_eq!(count.reads_event[0].0, TypeId::of::<game::Landed>());
}
