// SPDX-License-Identifier: GPL-3.0

#[test]
fn test_wait_until() {
    use std::time::Duration;
    let mut calls = 0;
    assert!(super::wait_until(Duration::ZERO, || {
        calls += 1;
        true
    }));
    assert_eq!(calls, 1);

    calls = 0;
    assert!(!super::wait_until(Duration::ZERO, || {
        calls += 1;
        false
    }));
    assert_eq!(calls, 1);

    calls = 0;
    assert!(super::wait_until(Duration::from_secs(5), || {
        calls += 1;
        calls == 3
    }));
    assert_eq!(calls, 3);
}

#[test]
fn test_extract_user_script() {
    let input = "other=stuff virtme.exec=`SGVsbG8K` is=ignored";
    assert_eq!(
        super::extract_user_script(input),
        Some("Hello\n".to_string())
    );
}
