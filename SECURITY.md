# Security policy

## Supported versions

Tempest is a pre-release that is built from source. Only the current `main`
branch receives security fixes. There are no binary releases.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub. Open the **Security**
tab of this repository and choose **Report a vulnerability**. If the button
is missing, use the **Security contact request** issue form without including
any vulnerability details, and a maintainer will reply with a private channel.
Never post vulnerability details in a public issue, pull request or discussion.

Include the commit you built, your macOS version, the steps to reproduce and
what an attacker gains. A small project that shows the problem helps most.

## What to expect

Tempest has a single maintainer, so responses are best effort. You can expect
an acknowledgement within 7 days. Fixes are prepared in a private advisory and
published with credit to the reporter, unless you ask not to be named.

## Scope

Of particular interest is anything that bypasses the project trust prompt, or
that runs project code, language servers, tasks or debuggers without the user's
consent. Other vulnerabilities in Tempest itself are welcome through the same
channel.

Please report a vulnerability in a dependency to that dependency's maintainers,
unless Tempest's use of it creates the problem.
