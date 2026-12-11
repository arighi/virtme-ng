# AGENTS.md

[CONTRIBUTING.md](CONTRIBUTING.md) applies to agents too, not only to human
contributors — read it before changing code or submitting anything. It holds the
commit rules (every commit needs a `Signed-off-by:` DCO line), the checks CI
runs, and the non-obvious pitfalls that silently break user setups.

## Comments and docstrings

- Comments state the *why* behind non-obvious code. What a function does
  belongs in its docstring, which callers and tools can read — a comment
  cannot.
- Keep both concise: one line when one line suffices, more only when each
  extra line adds something.
- Never restate what the code or its names already say, and never explain what a
  standard-library call does — `shlex.split()` splits like a shell; the reader
  knows.

Example - this module docstring is far too verbose (everything after the first
line restates the code or the obvious):

    These tests run vng in-process with the final check_call() mocked out,
    split the captured command string the way the shell would (shlex.split()),
    and check that every user-controlled value arrives as exactly one argument
    -- even when it contains spaces or shell metacharacters.

`"""Tests for the quoting of user-controlled values passed to virtme-run."""`
alone says everything a reader needs.

## Tests

- Test names are the spec: a test module gets at most a one-line docstring
  naming the behavior it pins down, and a test body needs no comments unless it
  sets a trap the reader would misread as a bug.
- One test per distinct behavior: more cases of the same behavior extend the
  existing test (parametrize); a different behavior gets its own test, so a
  failure names what broke.
- Share expensive setup with a fixture, not by merging assertions; merge only
  genuinely sequential state, and then name the test for the scenario.
