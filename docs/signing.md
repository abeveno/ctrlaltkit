# Code signing

Releases are not signed yet. [windows.yml](../.github/workflows/windows.yml) already contains the signing steps; they stay off until the project is
accepted by a signing service.

## SignPath Foundation (free for open source)

The certificate belongs to the SignPath Foundation, so Windows shows *SignPath Foundation* as the publisher.

1. Turn on two-step sign-in for the GitHub account, and read the [terms](https://signpath.org/terms).
2. Apply at <https://signpath.org/apply> with the address of this repository. They decide case by case and look at how well known the project is.
3. After they accept, in SignPath:
   - connect the GitHub repository as a trusted build system;
   - create the project `ctrlaltkit` with the signing policy `release-signing`;
   - create two artifact configurations, `programs` (`CtrlAltKit.exe` and `FileConverterShell.dll`) and `installer` (the setup program). `ffmpeg.exe` is not ours
     and is never signed.
4. In the GitHub repository, *Settings > Secrets and variables > Actions*:
   - variable `SIGNPATH_ORGANIZATION_ID`;
   - secret `SIGNPATH_API_TOKEN`.
5. Push a version tag. The workflow builds, waits for a person to approve each request in SignPath, and leaves the signed files as an artifact.

Add this to the README once the project is accepted, not before:

> ## Code signing policy
>
> Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).
>
> - Committers, reviewers and approvers: [abeveno](https://github.com/abeveno)
> - Privacy: see [PRIVACY.md](PRIVACY.md)

## Certum Open Source (paid)

A yearly certificate for a private person, issued after an identity check; the publisher is *Open Source Developer* followed by the person's real name. See
[Certum](https://shop.certum.eu/open-source-code-signing-on-simplysign.html) for the price and the countries it is offered in.

## What signing does not do

SmartScreen also looks at how many people have downloaded a file. A new signature can still show a warning for a while.
