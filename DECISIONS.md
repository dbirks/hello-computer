# Decisions

Step-back reviews and second opinions: what was said, what changed, and what was rejected. Lasting design decisions are in [docs/adrs](docs/adrs/).

## 1. End of phases 1 and 2 (23 December 2026, 04:40)

**Where things stood.** The clients, sandbox, mock sites, engine, benchmark and cluster jobs work. The first baseline passed 29 of 48 runs (60.4%). Mistral points at the right place 98.4% of the time, Qwen4 78.1%.

**Is this still the right approach?** Yes, with one correction. We accepted 28 benchmark tasks without proving that each could be completed. Two of the 16 regression tasks could not be done the obvious way, because clicking "Add to playlist" in the music mock closed the menu. That baseline is kept for the record but is not used for comparisons. Every task now needs a scripted solution made of real input events.

**Second opinion: Gemini Neon (`gemini-4-neon-high`).**

| Advice | Decision | Why |
|---|---|---|
| Fix the mocks, prove all tasks solvable, then take a new baseline before tuning | Taken | Otherwise we would tune against our own bugs |
| Look for input, focus and timing bugs before blaming the model | Taken | Repeated ctrl+a may be a real input fault; it is checked first |
| Put facts in the ledger (exact text, key, what changed), not the model's own observations | Taken | Facts cannot be hallucinated. Observations may be tried later as a separate change |
| Let the model choose how far to scroll | Taken, second | A fixed 5 notches jumps past the right entry in short lists |
| Add loop detection only after the causes are fixed | Taken | It would hide real bugs |
| Compare task by task; 16 tasks x 3 repeats is not 48 independent runs, and gains under about 15 points are hard to detect | Taken | A change counts only if it holds on a second fresh set of repeats |
| Holdout slowly becomes a second training set if checked often | Taken | Totals only, at audits only |
| Add more tasks | Later | Worth doing once the present tasks are proven |
| Drop the two-model design | Partly rejected | The goal asks for a fair test of Valen now that it is live. It gets one comparison, and the winner stays |

**Holdout exposure (05:16).** While checking on workers, the orchestrator saw the file names of 5 of the 12 holdout tasks (two news, three shop). Not their contents, checks or results. The names give away the general topic of each, so holdout is slightly less blind than intended. No change will be designed around them, and that worker's session will not be opened again. This should be weighed when reading the holdout totals.
