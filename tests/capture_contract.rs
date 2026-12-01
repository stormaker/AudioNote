use audionote::{AppScope, SessionGate, resolve_app};

fn rejects_missing_targets(resolve: impl Fn(i32, &[(i32, u32)]) -> Option<AppScope>) -> bool {
    let processes = [(100, 9), (104, 12)];
    resolve(104, &processes) == Some(AppScope::Only(12))
        && [0, 101, 103, 105, i32::MAX]
            .into_iter()
            .all(|missing| resolve(missing, &processes).is_none())
}

#[test]
fn only_the_requested_process_can_enter_a_targeted_tap() {
    assert!(rejects_missing_targets(resolve_app));
    assert!(!rejects_missing_targets(|pid, processes| {
        resolve_app(pid, processes).or(Some(AppScope::Only(processes[0].1)))
    }));
}

fn session_invariants(transition: fn(&mut SessionGate, u64, bool) -> bool) -> bool {
    for sequence in 0_u32..4_u32.pow(6) {
        let mut actions = sequence;
        let mut expected = None;
        let mut last_id = 0;
        let mut gate = SessionGate::default();
        for _ in 0..6 {
            let action = actions % 4;
            actions /= 4;
            let id = (action % 2) as u64 + 1;
            let start = action < 2;
            let allowed = if start {
                expected.is_none() && id > last_id
            } else {
                expected == Some(id)
            };
            if transition(&mut gate, id, start) != allowed {
                return false;
            }
            if allowed {
                if start {
                    last_id = id;
                }
                expected = if start { Some(id) } else { None };
            }
        }
    }
    true
}

#[test]
fn duplicate_start_and_late_stop_cannot_take_over_a_session() {
    assert!(session_invariants(|gate, id, start| {
        if start {
            gate.begin(id)
        } else {
            gate.finish(id)
        }
    }));
    assert!(!session_invariants(|gate, id, start| {
        if start {
            gate.begin(id)
        } else {
            gate.finish(1)
        }
    }));
}
