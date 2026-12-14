# Security

## Reporting a problem

Please report security problems privately, not in a public issue. Open the repository's
[Security tab](https://github.com/dexterbrylle/tada/security/advisories/new) and choose
**Report a vulnerability**.

Say what you found, how to reproduce it, and which version of Tada and macOS you use. Remove API keys
and account details from anything you attach.

## Supported versions

Only the [latest release](https://github.com/dexterbrylle/tada/releases/latest) gets security fixes.

## What matters most

Tada runs the command line tools you already have, and reads the DeepSeek and Moonshot API keys that
Pi saves. Reports about these are especially useful:

- an API key reaching anything other than its own vendor, or showing in a log, an error or the process
  list
- Tada running a program or a command it should not
- output from a tool, or a reply from a vendor, that does more than fail to parse
- a release that does not match its signature, its checksum or its source
