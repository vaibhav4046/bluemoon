# Saving tokens

Blue Moon tries to make no model call before it makes a small call.

- Simple commands, such as scroll, zoom, and open an application, need no model call.
- Screen capture sends a frame only when the screen changes, or at a set interval.
- A turn gets only the last 10 lines of the chat history. The log keeps 24 entries.
- The first fallback model gets a turn only after a failure or a repeat.
- The default decider is offline.
- The UI element table is used again while the screen does not change.
- `model.max_tokens` limits the model output.

## Optional Headroom proxy

`bluemoon.example.toml` has PRESET 5 for a local [Headroom](https://pypi.org/project/headroom-ai/) proxy. Headroom is a separate product. The configuration has a parse test. We did not test a live proxy, and we give no saving value.
