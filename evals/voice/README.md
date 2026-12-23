# Voice end-to-end stories

`stories.json` defines the three stories `scripts/voice_e2e.sh` runs:

- **a** a spoken request alone; the task is completed.
- **b** a spoken request, then during the run a spoken correction of a
  detail; the final state shows the corrected detail and the uncorrected
  part is still done.
- **c** a spoken request, then "stop"; the run ends as cancelled within 2 s
  of the end of the word, and nothing is done afterwards.

Each story names its clips (copied from `evals/audio_fixtures` to the fixed
names `request.wav`, `correction.wav`, `stop.wav` the feed plan and the
timing report use), the text each clip speaks, the trigger file the client
touches mid-run (`null` for story a), and the checks on the mock mail
site's state afterwards — the same pointer/op checks bench uses.