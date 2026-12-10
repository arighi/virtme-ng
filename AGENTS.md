# AGENTS.md

[CONTRIBUTING.md](CONTRIBUTING.md) applies to agents too, not only to human
contributors, and it is a hard requirement: read it before changing code or
submitting anything and follow every rule in it. It holds the checks CI runs
and the non-obvious pitfalls that silently break user setups. This file adds
only the rules LLMs get wrong on a regular basis.

## Commits

Never add a `Signed-off-by:` line yourself. Only a human can certify the DCO,
and the name on the sign-off is the person responsible for the change. An
optional `Assisted-by:` tag (Linux kernel style) is fine.

## Bug fixes

Follow the *Bug fixes* rules in [CONTRIBUTING.md](CONTRIBUTING.md), and
report results as they happened: never claim a build, test or reproducer run
that did not happen.

## Comments and docstrings

LLMs regularly over-document. The rules, including an example of the failure
mode, are in the *Comments and docstrings* section of
[CONTRIBUTING.md](CONTRIBUTING.md); apply them to every comment, docstring,
README and help-text change.
