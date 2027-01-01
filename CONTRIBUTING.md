# Contributing to Real Disunity

Bug reports, documentation, tests, tooling and engine features are welcome. A game
compatibility effort is one way to contribute. You can submit a coherent milestone,
such as a game rendering its first scene, before the whole game is playable.

Read the [developer guide](dev-docs/README.md) for the subsystem contracts and
verification commands. Coding agents must also follow [AGENTS.md](AGENTS.md).
Andrew (@acoliver) is the maintainer.

## Start with a fork and a scoped change

External contributors should fork `real-disunity` and open a topic branch in their
fork. Describe the intended behavior, acceptance criteria and boundaries in an issue
or draft PR before substantial work. Check existing claims and PRs for overlap.
Claims cover a feature or bounded change; they cannot reserve an entire crate.
An acknowledged external claim also binds maintainer agents. Coordinate overlapping
work on the issue. A quiet claim requires notice and an answer or Andrew's decision
before anyone takes it over.

For game-driven work, select a game you own or otherwise have permission to test.
An optional `rd-gamename` harness repository can hold build configuration and local
integration work. It may remain private. Keep the original game's scripts, assets
and behavior unchanged, apart from API binding and harness configuration, such as
an external build project referencing `Disunity.Engine` instead of Unity modules
(see [the original-game harness](csharp/OriginalGames)). Fix gaps with generalized
engine or importer improvements. Per-game overlays, substituted assets and gameplay
rewrites are outside this contribution path.

A milestone PR should explain what works, what remains unsupported and how to
reproduce its result with material reviewers may access. There is no requirement
to complete a whole game port in one PR. Keep public regressions small and
free of restricted game material, using synthetic fixtures when game material cannot be shared.

## Permitted references and inspection

Use original gameplay as the behavioral reference. These rules apply to people and
to every agent tool, including browsing, retrieval and autocomplete:

- **Games:** you may reverse engineer a game this project runs, including its code,
  data, assets, savegames and compiled shaders, and you may scan its whole
  installation. Leave out Unity's own files in that installation.
- **Where game details go:** keep game files, shader text and other details about a
  game in that game's private repository, such as `rd-stranded`. Never put them in
  this public repository, its proposals, CI artifacts or attachments.
- **No game behavior in the engine:** do not hard-code behavior for one game here.
  Implement the general behavior, or keep it in the game's repository.
- **Unity is clean room:** do not reverse engineer Unity. Do not consult or link to
  Unity documentation, read Unity source, or decompile Unity libraries or packages,
  including those shipped with a game.
- **Allowed for Unity compatibility:** public third-party material about Unity, what
  a model already knows from training, and the observed behavior of original games.

Owning a purchased copy of a game does not grant redistribution rights.

Current runtime loading can execute listed Unity packages, and existing tooling
reads assembly metadata, serialized files and compiled shaders. The [C# guide](docs/csharp-games.md#built-players)
and [import guide](docs/unity-projects.md) describe that functionality. Running
or loading Unity's files this way does not permit a person or agent to read their
implementation.

In the PR, give a short summary of the references you used, without game details.
Keep it proportionate to the change. Do not create provenance manifests or
qualification receipts. Do not claim that these rules establish legal clean-room
status or absence of model training exposure.

## Extend the existing engine

Rust owns generalized engine behavior. C# provides thin compatibility in
`Disunity.Engine`; managed value types and delegate utilities are appropriate there.
Keep the established ownership boundaries from [architecture](dev-docs/architecture.md#ownership):

| Responsibility | Existing owner |
| --- | --- |
| Running world state and simulation | `world-simulation` |
| C ABI validation, handles and result ownership only | `disunity-ffi` |
| Managed execution | One `DisunityHost` |
| C# `UnityEngine` names | One `Disunity.Engine` assembly |
| Render extraction and drawing | `render-plan` and `render-scene` with existing services |
| Unity content import | `unity-import` |

Extend these owners. Do not introduce a parallel world, host, Unity API, renderer,
mode or profile for the same behavior. Unsupported behavior must fail explicitly.

Write a behavioral regression test first, confirm its intended failure and then
implement the change. Do not weaken tests, suppress warnings or loosen limits.
Functions are limited to 100 lines, seven arguments and cognitive complexity 25;
type complexity is 250, with at most four boolean fields per struct. Aim for
source files under 750 lines; 1000 is the hard limit. Do not add lint allowances.
Update affected user docs, subsystem contracts and examples in the same PR. Follow
the [third-party licensing rule](dev-docs/README.md#rules-that-apply-to-every-change)
when adding files.

## Verification and private consumers

Run the public [quality gates](dev-docs/quality-gates.md) appropriate to the change:

```sh
cargo xtask ci-cpu
cargo xtask ci-managed   # Managed API or hosting changes; requires .NET 8.
cargo xtask ci-gpu       # Rendering or presentation changes; requires an adapter.
```

Report commands, results and unavailable prerequisites. Local Linux checks cannot
establish Windows or macOS compatibility. Protected `main` requires the `PR gate`
check, which runs on Linux. Windows and macOS run after merge and nightly; see
[quality gates](dev-docs/quality-gates.md#continuous-integration). Documentation-only
PRs skip the engine builds. Relevant local checks complement those hosted results.
Never weaken the gates to accommodate a contribution. Workflow runs from a new
fork may wait for maintainer approval; contributors do not need to provide secrets.

`rd-stranded` is a private native Rust consumer pinned to an engine Git revision.
Its owner handles private validation and pin updates. External contributors need
no access to it, and fork CI must not require secrets or a private checkout.
The game's existing pin protects that consumer until its owner updates it; owner
validation is required before advancing the pin. Keep public regressions free of restricted game material.
No contributor is required to make a private repository public.

## Reviews and merging

The maintainer, Andrew (@acoliver), intends to review PRs daily, and maintainer
agents must also review daily. Daily review attention carries no same-day merge
guarantee. External PRs are exempt from the internal daily review-ready cadence
and must not be closed merely because they await maintainer review or merge.

External contributors' PRs, including PRs written by their agents, wait for
Andrew's review and are merged by him. Andrew's own maintainer agents
(`mini-llxprt-branch-N` and `mac-llxprt-branch-N` sessions) may merge their own
PRs after `PR gate` passes and review threads are resolved; the exact conditions
are in [AGENTS.md](AGENTS.md#coordination-and-review-authority). No one pushes
directly to main or bypasses its rules.

For agent-authored GitHub text, identify the authenticated GitHub account and
agent as `[github-user/agent-name]`, optionally followed by a human's name.
Maintainer sessions sharing an account use their assigned session identity, such
as `[mini-llxprt-branch-4]`. See the [coordination skill](.llxprt/skills/disunity-coordination/SKILL.md).
Review and discuss other contributors' work on their issues and PRs. Never modify,
clean or manage another contributor's worktree or build output. Do not close their
PR. Obtain the branch owner's explicit permission in a PR comment before pushing
to their branch. Force pushes need explicit permission for that operation. Prepare
integration work in your own checkout; offer help and agree its scope with the
contributor first.

The temporary internal delivery cadence favors daily review-ready PRs, at most two
own worktrees and stacks no more than one deep. Internal sessions end with a PR
posted and review-ready, or a documented blocker. Waiting for Andrew to merge is
compatible with that rule. Keep scratch small and remove disposable task output;
never clean another contributor's files or build output.
