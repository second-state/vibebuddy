---
status: accepted
---

# The user picks one way to hear and one way to speak

Speech recognition had grown to four ways (our voice service, Groq with the user's own key, a server of their own, this computer), and spoken replies to three (the Character's voice, a server of their own, this computer). Which one was used followed from which keys and servers were set, in an order the user had to read about, and the settings for them were spread over three cards. On 2027-01-01 dragon agreed to regroup them.

- **Two cards on the General page, "Speech recognition" and "Spoken replies".** Each starts with two: Online, or On this computer. Only under Online are there services to pick from, and only the picked one shows what it needs. A flat row of four ways was tried first, and dragon found two levels clearer.
- **The pick is explicit, and nothing else is used.** A way that isn't set up, fails or isn't ready doesn't fall back to another one. This keeps the rule of ADR-0029 and ADR-0030 and replaces the order of precedence in both, and the one in ADR-0024.
- **Until the user picks, the daemon uses what is set up**, in the old order: their own server, else our service; and their own server, else the Character's voice. So nobody's voice changes with the update, and the App shows the way in use as picked.
- **Groq is no longer a way of its own.** Many users don't know the name, and its recognition works like OpenAI's: the daemon sends it the same request as any server of the user's own. "Your own server" can fill in Groq's address and model, which leaves the key to type. A Groq key saved by version 0.6.9 or earlier becomes the user's own server at the first start, so it keeps working, and shows there with Clear. A server they had already set is kept instead. This replaces the Groq key of ADR-0023 and ADR-0024.
- **What is set for a way is kept while another one is picked.** Switching back needs no typing, and Online goes back to the service used last.
- **The keys for the Characters' voices stay within reach.** Making a Character uses them too, so they get a card of their own while replies are spoken another way.

## Consequences

- A key that Groq refuses no longer turns voice off until it is changed. The box says the server refused the key, the App shows it in red, and the next command asks again, as for any server of the user's own.
- Going back to an older version after the update means typing the Groq key again.
- A user can pick a way before it is set up. Voice commands then stop, or replies stay text, and the card says what is missing.
- Another way, such as another cloud voice, is one more value in `recognition.rs` or `reply_voice.rs` and one more branch in each App's card.
