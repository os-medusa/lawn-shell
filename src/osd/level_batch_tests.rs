// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::{notification::presentation::Admission, osd::model::LevelStamp};
fn a(rev: u64) -> LevelAuthority {
    LevelAuthority {
        admission: Admission {
            session_epoch: 1,
            output_epoch: 1,
        },
        stamp: LevelStamp {
            epoch: 1,
            revision: rev,
        },
    }
}
fn accepted(q: &mut BatchOwner, authority: LevelAuthority, v: i32) -> ReviewedLevelBatch {
    let (pin, token) = q.stage(authority, &[LevelChange::Brightness(v)]).unwrap();
    q.accept(pin);
    token
}
#[test]
fn exact_fifo_and_one_inflight_completion_no_replay() {
    let mut q = BatchOwner::default();
    let first = accepted(&mut q, a(1), 10);
    let second = accepted(&mut q, a(1), 20);
    let Take::Ready(dispatch) = q.take(first) else {
        panic!("first")
    };
    assert_eq!(dispatch.changes(), [LevelChange::Brightness(10)]);
    assert!(q.has_work());
    let receipt = dispatch.complete(Ok(()));
    assert!(q.receipt_current(&receipt));
    assert_eq!(q.finish(receipt), Finish::Accepted);
    let Take::Ready(dispatch) = q.take(second) else {
        panic!("second")
    };
    assert_eq!(dispatch.changes(), [LevelChange::Brightness(20)]);
    assert_eq!(q.finish(dispatch.complete(Ok(()))), Finish::Accepted);
    assert!(!q.has_work());
}
#[test]
fn unaccepted_stale_recreated_and_out_of_order_tokens_cannot_send() {
    let mut q = BatchOwner::default();
    let (_, never) = q.stage(a(1), &[LevelChange::Brightness(1)]).unwrap();
    assert!(!q.queued(&never));
    assert!(matches!(q.take(never), Take::Stale));
    let old = accepted(&mut q, a(1), 10);
    let mut new = BatchOwner::default();
    let current = accepted(&mut new, a(1), 20);
    assert!(!new.queued(&old));
    assert!(matches!(new.take(old), Take::Stale));
    let next = accepted(&mut new, a(1), 30);
    assert!(matches!(new.take(next), Take::OrderViolation));
    new.clear();
    assert!(matches!(new.take(current), Take::Stale));
    assert!(!new.has_work());
}
#[test]
fn bound_includes_inflight_and_partial_failure_keeps_no_reusable_token() {
    let mut q = BatchOwner::default();
    let first = accepted(&mut q, a(1), 0);
    let Take::Ready(dispatch) = q.take(first) else {
        panic!()
    };
    let mut tokens = vec![];
    for _ in 1..MAX_BATCHES {
        tokens.push(accepted(&mut q, a(1), 1));
    }
    assert!(q.stage(a(1), &[LevelChange::Brightness(2)]).is_none());
    let receipt = dispatch.complete(Err(SubmitError::Unknown));
    assert_eq!(q.finish(receipt), Finish::Failed);
    q.clear();
    for token in tokens {
        assert!(matches!(q.take(token), Take::Stale));
    }
    assert!(!q.has_work());
}
