use crate::poll_url::strip_cred_query;
use crate::tests_poll::{CURSOR1, CURSOR2, POLL_REQ, commit_ok, machine, ready, split};
use crate::{LongPollMachine, PollConfig, PollOut};
use compact_str::CompactString;

const CRED: &str = "sid";
const RESTORED: &str = "https://poll.example/fetch?sid=secret&sid=again&cursor=1#frag";
const CLEAN: &str = "https://poll.example/fetch?cursor=1#frag";
const ROTATED: &str = "https://poll.example/fetch?cursor=2&sid=next#frag";
const CLEAN2: &str = "https://poll.example/fetch?cursor=2#frag";
const ONLY_CRED: &str = "https://poll.example/fetch?sid=secret";
const NO_QUERY: &str = "https://poll.example/fetch";

fn cred_machine() -> LongPollMachine {
    LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &[CRED]).unwrap()
}

#[test]
fn strip_keeps_other_params_and_the_fragment() {
    let names = [CompactString::from(CRED)];
    assert_eq!(strip_cred_query(RESTORED, &names), CLEAN);
    assert_eq!(strip_cred_query(ONLY_CRED, &names), NO_QUERY);
    assert_eq!(
        strip_cred_query("https://poll.example/fetch?cursor=1", &names),
        "https://poll.example/fetch?cursor=1"
    );
}

#[test]
fn restore_and_rotation_strip_credential_query_names() {
    let mut poll = cred_machine();
    let mut out = PollOut::new();
    poll.set_session_live(true, 0, &mut out);
    poll.set_online(true, 0, &mut out);
    poll.restore_url(RESTORED, 0, &mut out).unwrap();
    assert_eq!(poll.fetch_base_url(), CLEAN);
    assert_eq!(out.send[0].url, CLEAN);
    poll.on_outcome(
        crate::tests_poll::ok(&out, alloc::vec::Vec::new()),
        1,
        &mut out,
        |_| Ok(split(Some(ROTATED), 1, 0)),
    );
    let due = poll.next_due_ms().unwrap();
    let (_, url) = commit_ok(&mut poll, &mut out, due);
    assert_eq!(url.as_deref(), Some(CLEAN2));
    assert_eq!(poll.fetch_base_url(), CLEAN2);
    assert_eq!(out.send.last().unwrap().url, CLEAN2);
    assert!(!poll.fetch_base_url().contains(CRED));
}

#[test]
fn unstored_restore_commits_the_current_url_without_rotation() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    poll.on_outcome(
        crate::tests_poll::ok(&out, alloc::vec::Vec::new()),
        1,
        &mut out,
        |_| Ok(split(None, 1, 0)),
    );
    let due = poll.next_due_ms().unwrap();
    let (count, url) = commit_ok(&mut poll, &mut out, due);
    assert_eq!(count, 1);
    assert_eq!(url.as_deref(), Some(CURSOR1));
}

#[test]
fn failed_flush_moves_the_commit_deadline_forward() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    poll.on_outcome(
        crate::tests_poll::ok(&out, alloc::vec::Vec::new()),
        1,
        &mut out,
        |_| Ok(split(Some(CURSOR2), 1, 0)),
    );
    let due = poll.next_due_ms().unwrap();
    let err = poll.flush(due, &mut out, |_| Err(()));
    assert_eq!(err, Err(()));
    let retry = poll.next_due_ms().unwrap();
    assert_eq!(retry, due + 1_000);
    let mut ran = false;
    poll.flush(due, &mut out, |_| {
        ran = true;
        Ok::<(), ()>(())
    })
    .unwrap();
    assert!(!ran);
    let err = poll.flush(retry, &mut out, |_| Err(()));
    assert_eq!(err, Err(()));
    assert_eq!(poll.next_due_ms(), Some(retry + 2_000));
}

#[test]
fn failed_first_batch_then_success_keeps_the_next_window() {
    let mut poll = machine();
    let mut out = PollOut::new();
    ready(&mut poll, &mut out);
    poll.on_outcome(
        crate::tests_poll::ok(&out, alloc::vec::Vec::new()),
        1,
        &mut out,
        |_| Ok(split(Some(CURSOR2), 501, 0)),
    );
    assert_eq!(poll.next_due_ms(), Some(1));
    let err = poll.flush(1, &mut out, |_| Err(()));
    assert_eq!(err, Err(()));
    assert_eq!(poll.next_due_ms(), Some(1_001));
    let (count, url) = commit_ok(&mut poll, &mut out, 1_001);
    assert_eq!(count, 500);
    assert!(url.is_none());
    assert_eq!(poll.next_due_ms(), Some(1_017));
}

#[test]
fn credential_name_cap_rejects_an_oversized_list() {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
    assert_eq!(
        LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &names).err(),
        Some(crate::PollError::Url)
    );
    let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
    assert!(LongPollMachine::new(POLL_REQ, PollConfig::DEFAULT, &names).is_ok());
}
