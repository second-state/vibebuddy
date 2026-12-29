---
status: accepted
---

# A brief says the Agent's own words after the line, and is off until the user turns it on

The needs-input line says that an Agent waits, not what for, so the user has to walk to the computer to find out whether it matters. ADR-0007 has every line written and synthesized in advance, which can't cover this. We decided to add a **brief** (`docs/briefs.md`): after the line, the box says what the Agent waits for, synthesized when it is spoken. Lines stay as ADR-0007 has them.

ADR-0007's objections, and how a brief meets them:

- **Delay.** The line plays first, from the box's flash. The brief follows whenever its audio comes.
- **Failure.** Without a network, a key or credit there is no brief, and the user still heard the line. No fallback is needed.
- **Unreviewed text.** No model writes it, as in ADR-0009. The words are the Agent's own, in a fixed sentence.
- **Privacy.** This is the real cost: the Agent's text leaves the computer for the speech provider. So briefs are off by default, the switch says where the text goes, and the hook hands over only a tool call's `description` or the last paragraph of a reply that asks, only when the daemon asks for it. The command itself never leaves the hook.

## Considered options

- **A model that sums up the session.** Clearer sentences, but it costs a call for each wait, needs more of the session than the hook hands over, and breaks ADR-0009.
- **The brief instead of the line.** One sentence rather than two, but the alert would come seconds late and need the line as a fallback anyway.
- **Showing the text on the box instead.** The box is often heard, not looked at, when an Agent starts to wait.

## Consequences

- The firmware has to play them (`BRIEFS 1`), so the feature needs a firmware release; both Apps say so to a box without it.
- The box speaks in two ways: lines from the pack, and live speech in the same Character's voice. A line always wins over a brief.
- It comes before approving by voice: nobody should approve what they haven't heard.
