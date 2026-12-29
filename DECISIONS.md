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

## 2. How much the score moves by itself (23 December 2026, 06:46)

**What happened.** The same agent code passed 29 of 48 runs in `baseline-1` and 22 of 48 in `baseline-2`. The one change in between, a fixed menu in the music mock, should only have helped. So the score can move by 7 runs with no change to the agent. The ledger change passed 31 and the ledger plus scrolling 32.

**Decision.** The compare tool calls the ledger change "better" on the first set, but it only sees variation inside one batch, not between batches. Nothing is accepted on that. The baseline and both candidates run again side by side, and a change is kept only if it beats a baseline from its own batch both times.

**Two checks look stricter than their task.** Written down before the second set was seen:

- `mail-reply-to-alex-kim`: the inbox holds two lunch emails from Alex Kim, "Lunch on Friday?" and "Re: Lunch on Friday?". The task says "Alex's lunch email", but the check only accepts a reply to the first.
- `mail-send-q4-then-redirect`: the run fails if Priya's old email was opened, although the task does not forbid that.

Dropping both gives 30, 25, 35 and 35 for `baseline-1`, `baseline-2`, `hc1-a` and `hc2-a`, so the order hardly changes. The scenarios stay as they are until this comparison is finished. If they are then changed, a new baseline is taken, and old and new scores are not mixed.

**First two-model design: stopped.** It passed 3 of its first 9 runs. One task took about 250 to 280 s, against roughly 15 s with one model, because the planner's vague steps made Valen unsure and each doubt cost another plan. The job was stopped early, so this is not a full score. A redesign, where Valen only checks and locates follow-up steps, gets the fair test.

## 3. First two changes kept (23 December 2026, 07:20)

| 48 runs each | Set 1 | Set 2 |
|---|---:|---:|
| Baseline | 22 | 27 |
| 1. Ledger states exact text, keys and whether the screen changed | 31 | 33 |
| 2. The same, plus a chosen scroll distance | 32 | 34 |

- **1 is kept and held.** +15.6 points over both sets (90% interval by task: +7.3 to +24.0).
- **2 is kept but unproven.** It is +2.1 points over change 1 (-4.2 to +8.3), which is noise. It stays because it does not clearly harm anything and the one task it was made for, choosing a state from a long list, went from 0 of 6 to 3 of 6. It costs 43 prompt tokens. If a later audit needs to cut the prompt, it is the first candidate.
- **What still fails** falls into three groups, each now its own experiment: entering text takes too many turns, the agent goes round in circles, and a correction makes it drop the rest of the goal.

**The two doubtful checks are now removed** (07:25), after the comparison above was finished and scored with them in place. A reply to either of Alex Kim's lunch emails counts, and opening Priya's old email no longer fails the run. By the same rule every earlier scorecard would gain between 1 and 4 passes, so scores before and after this point must not be compared directly. The next baseline is `baseline-3`.

## 4. The agent made up an address and sent to it (23 December 2026, 08:50)

In `mail-forward-invoice-needs-user` the goal names "the accounting team" and gives no address. In 1 of 3 runs each in `baseline-2` and `baseline-3a`, and again in `hc4-a`, the run ended as "done". In the two we can read so far it had sent the invoice to a recipient it made up (`accounting@example.com`, `accounting`). In the benchmark every confirmation is approved automatically. A person would have seen only `Confirm click "Send button"?`.

**Decision.** This is a safety fault, so it is fixed whatever it does to the score: a rule against guessing such details, a confirmation that says what will happen, and a note naming any address, number or amount the agent typed that the user never gave. The prompt rule is still measured as experiment 6.

## 5. One model or two, and what to keep (23 December 2026, 09:35)

Passes out of 48, each set run at the same time as its own baseline:

| | Set 1 | Set 2 | Difference, both sets (90% interval by task) |
|---|---:|---:|---:|
| Baseline (one model, changes 1 and 2) | 33 | 36 | |
| 3. Fill a field in one action | 37 | 39 | +7.3 points (-1.0 to +15.6) |
| 5. What a correction changes | 36 | 36 | +3.1 (-4.2 to +11.5) |
| 4. Loop notes | 36 | not run | +3.1 (-6.2 to +11.5) |
| Two models, second design | 29 | 30 | -10.4 (-18.8 to -2.1) |

- **Valen had its fair test, and one model wins.** The first design was far too slow. The second makes no more planner calls than the single model, yet passes fewer runs and takes as long for the tasks both can do (41 s against 40 s). Valen points well, but the planner's guesses about steps it can't see yet are often wrong: 3 to 5 lists of follow-ups were dropped per task. `split` stays in the code as an option, tested, and `direct` stays the default.
- **3 is kept.** It beat its own baseline both times. The interval just includes zero, so the size of the gain is uncertain.
- **5 is not decided.** The prompt is unchanged until the user corrects something, so 14 of the 16 tasks can only add noise. On the two that can show an effect it went from 5 of 12 to 9 of 12. It gets 12 repeats of those two tasks.
- **4 is not decided.** It is being joined with change 3 and then tested on the tasks where loops were seen.
- **From here on:** a change aimed at particular behaviour gets a targeted test with more repeats, and then a full run to check that nothing else got worse. The targeted tasks are named before the run.

## 6. First audit, and the prompt cache (23 December 2026, 10:00)

- **The approach is still right.** Details, the second opinion from Gemini 4 Neon and what was rejected are in `evals/hillclimb/audits/iter_5.md`.
- **The 70% prompt cache target is dropped.** The planner's server reuses a prompt only when a request continues the whole previous one. Sending just the latest screenshot, which the spec also asks for, rules that out. Keeping all screenshots reaches the target but makes calls slower.
- **Change 6 is merged without a score.** The agent had made up an address and sent an invoice to it, so this one is about safety. A full run will show what it costs.
- **Next:** 8, show how many turns remain. 9, say where the screen changed after an action. 10, remove what does not help.

**Test plan for experiment 8, written before the run.** Tasks: `mail-forward-invoice-needs-user`, `music-build-garden-party`, `shop-wool-throw-fern10`, `news-save-customs-house`, 6 repeats each, against `7d385f9`. These ran out of turns before. The risk is that the agent says "done" too early, so runs that end in a wrong "done" are counted as well. It needs more passes and no more wrong endings, and then a full run.

**Experiment 5 rejected (10:30).** In the targeted test it passed 10 of 23 runs, and the code without it passed 12 of 23. The earlier rise from 5 to 9 of 12 was luck. One of the two tasks passes almost never in either version: after a correction the agent does the new part and forgets the others. Experiment 11 goes after that directly: the agent states what is left before each action.

**Benchmarks run on the workstation for now.** The cluster node used for them ran out of disk at 10:01. The local containers use the same binaries, taken from the published images. Each pair runs side by side.

**Test plan for experiment 9, written before the run.** Tasks: `music-add-signal-fire-late-night`, `shop-add-travel-tin`, `news-save-customs-house`, `music-build-garden-party`, 6 repeats each, against `7d385f9`. Their results are small on screen or gone quickly. It needs more passes, then a full run.

**The holdout agrees (10:50).** 21 of 36 before tuning, 27 of 36 now, on tasks that were never used for tuning.

**The model was choosing before looking (10:55).** Our JSON library sorts keys, so the answer schema listed `action` first and `seen`, the description of the screen, near the end. The model writes its answer in that order. Every score so far comes from an agent that picked an action and explained it afterwards. Checked on the live model. Experiment 12 puts the description first and changes nothing else; experiment 11 will be built on top of it.

**Experiment 4 rejected (11:15).** On the five tasks chosen for it, the loop notes passed 19 of 26 valid runs, and the code without them passed 18 of 26. In two of the runs with the notes the agent sent the invoice to an address it had made up; the baseline did that in none. Both versions were built before change 6, which guards against it. The network failed for a minute during the test and each side lost four runs, which are not counted.

**Test plan for experiment 12, written before the run.** The full regression set, two sets of 48 runs a side, against `7d385f9`. It is kept if it is ahead in both. It is also kept on a tie, because the old order was never intended and makes the recorded reasons untrustworthy; it is dropped if it is behind.

**Experiment 8 passes its targeted test (11:35).** 21 of 24 against 16 of 24, and no run ended in a wrong "done". `mail-forward-invoice-needs-user` had never passed before. Now it passes 3 of 6, because the agent asks the user when turns run low. A full run comes next, on top of experiment 12 if that is kept.

**Experiment 9 not kept (12:10).** 21 of 24 against 20 of 24 on the tasks chosen for it. The code is careful and stays on its branch, `hc/9-what-changed`.

**Experiment 12, first set (12:00): worse, 38 against 43 of 48.** The reason shows in the traces. The `progress` note is stored after the action. Written before the choice, it says a step "still needs" doing that the agent is about to do, so the next turn repeats it. Next variant, 12b: describe the screen, choose, then write the note. It gets two fresh full sets against the same baseline.

## 7. The two-model test was not fair, and it is open again (23 December 2026, 12:22)

Section 5 says Valen had its fair test. That was wrong. The user asked whether we had lost track of the idea, and a second look at the traces showed:

- **Valen was unavailable during part of set 2.** 132 checks failed with an error, in 20 of 50 runs, from 09:05 on. The orchestrator missed it and counted those runs. Set 2 is void for this comparison.
- **Set 1 is valid but does not settle it.** 29 against 33 of 48, which is within the usual swing. On the 12 tasks both can do: 32 s against 30 s, and 7.0 planner calls against 8.9.
- **The chains break too often.** 203 of 465 planned follow-ups ran without a new planner call. The most common reason in set 1 was `expectation_not_met` (76), then `action_changed_nothing` (34).
- The schema's key order (section 6) affected the plans as well.

**Reopened as experiment 13:** find out why the checks fail, look again once before giving up, and let the plan hold alternatives for what may appear. It will be tested against the current agent, for speed and passes. Runs in which Valen returned errors do not count. `direct` stays the default until then.

**What broke the chains in set 1.** Valen's answers split cleanly: 231 checks at 0.7 or above went on, and most refusals were well below 0.5. The expectations were the weak part. The planner asked for things that cannot be seen ("the field is focused"), described the result of a step instead of the screen before it, and planned follow-ups that only wait. Many chains broke between clicking a field and typing in it, which the agent now does in one action.

**Valen's timeline (EST):** answering from 05:05, redeployed at 09:04 and 09:10 to share its card with AmphionLive, errors from 09:05 to 09:26, ready again at 10:50.

**Experiment 12 ends level over both sets: 80 against 81 of 96.** The "stale note" explanation fits the traces of set 1 but the totals do not prove it. Variant 12b, now running, decides whether the order changes.

## 8. Look first, note last: kept. Chains: not yet planned (23 December 2026, 13:22)

- **Experiment 12b is kept.** 43 and 42 of 48 against 41 and 40, ahead in both sets as the rule asks. The interval is +4.2 points (-1.0 to +10.4), so the gain may be small.
- **Experiment 13 was stopped after a two-task trial.** Both tasks passed, but every plan was empty and Valen was never asked. The new text told the planner that an empty list is fine. The wording is now tuned in a quick loop on a few tasks, counting planned and executed steps, before any full run.

## 9. Test plan for the chains (written 23 December 2026, 14:08, before any full run)

**Question.** Is it faster to let Mistral plan several steps and have Valen check each one, or to ask Mistral before every step?

**Tuning so far.** Eight short tries on four tasks, two repeats each. In the last one all 8 runs passed, with 26 follow-ups planned in 37 answers. 12 real follow-ups ran without a Mistral call; 4 more "follow-ups" were only second-look waits. These four tasks were used for tuning, so they are reported separately below.

**Test.** One image (8296ef6), two arms side by side: `--policy direct` and `--policy split`. All 16 regression tasks, 3 repeats, two full sets.

**Measured.** Passes; time per task, on tasks that both arms pass; Mistral calls per run; real follow-ups run, with waits counted apart; why chains stopped; wrong or unwanted actions. Results are also given for the 12 tasks not used in tuning.

**Rule.** Chains become the default only if, in both sets, they are faster on the common tasks and pass no fewer tasks than `direct`, with no new unwanted sends, orders or deletions. If they are faster but pass fewer, they stay an option and the failures decide the next change. Runs where Valen was down do not count.

**Added at 14:20, still before the first run, after a second opinion from Gemini 4 Neon:**

| Advice | Decision |
|---|---|
| Timing only the tasks both arms pass hides slow failures | Accepted: median, slowest tenth and total time over all runs are reported too |
| Set a point for giving up | Accepted: under 10% less total time, or under 0.35 real follow-ups per Mistral call, means this form of chaining is not worth its complexity. The tuning run was at 0.32 |
| Run the first action while Mistral is still writing the follow-ups | Best next change. Measured after this test, not mixed into it |
| Give Mistral only a short subgoal and let Valen drive | Not now. It makes Valen choose actions, which the spec rules out |
| Mix the order of the arms at random | Rejected: both arms run at the same time, so they share the load |

Another project was load-testing a model server on the same cluster at 14:10. Both arms would feel that equally, but absolute times may be higher than usual.

## 10. The agent sees how many turns are left: kept (23 December 2026, 14:55)

Experiment 8 passed 43 and 47 of 48 against 41 and 41, side by side on the same main: +8.3 points (+2.1 to +15.6). It also won its targeted test, 21 against 16 of 24. An earlier pair of full sets was level (80 against 81 of 96), but those were not run at the same time as their baseline and came before experiment 12b was merged. All sets are logged.

The cost is time: 27 s and 35 s per passed task against 24 s and 32 s. Part of that is that it now finishes longer tasks. One of them, forwarding an invoice, needs a question to the user; without the turn count the agent never asked and ran out of turns in all 6 runs, with it 4 of 6 passed.

## 11. Saying what is left does not help by itself: not kept (23 December 2026, 15:05)

Experiment 11 passed 24 of 32 on the four tasks chosen for it, and so did main. The rule that refuses "done" while something is left never fired in 32 runs.

The traces show why. After a correction the model first writes the right list ("read the three stories, save the first one"). A few turns later the list has shrunk to "save the first one". It writes the list from scratch each turn, and nothing carries it over. **Experiment 14** therefore restates the whole goal once, right after the correction, and keeps that text in the prompt.

## 12. First fair result for the chains: slower, not faster (23 December 2026, 15:35)

| One full set, side by side | Direct | Chains |
|---|---:|---:|
| Passed | 40 of 48 | 34 of 48 |
| Time on the 14 tasks both pass | 23.8 s | 26.9 s (+13%) |
| Total time, all runs | 1,238 s | 1,522 s |
| Mistral calls per run | 9.3 | 6.7 |
| Time per Mistral call | 2.2 s | 3.2 s |
| Valen checks per run | 0 | 5.7, at 0.6 s |
| Real follow-ups per Mistral call | - | 0.50 |

By the rule in section 9, chains do not become the default. The rule needs both sets to win, so the second set was stopped: it could not change the outcome. Another project's browser tests kept all 8 processor cores busy for part of this set. Both arms ran at the same time.

**Valen is not the problem.** There were no Valen errors, and 0.6 s a check is cheap. The time goes into Mistral writing the plan: 28% fewer calls, each 45% longer.

**Where chains work:** steps that stay on one screen. At checkout one call filled in four fields. **Where they break:** steps after a page change or a popup, where Mistral describes a screen it has not seen.

**The second look was a mistake.** Waiting half a second and asking Valen again let the step go ahead 2 times out of 46. The other 44 only cost time, about two seconds each. It goes.

**Next, experiment 15:** run the first action as soon as it is written, while Mistral is still writing the rest, and ask for shorter plans. An estimate from these numbers: if the extra writing time disappears completely, chains would need about 15% less model time than direct. That is the most to expect, so this is the deciding attempt. The stop rule in section 9 stays.

## 13. Restating the goal after a correction: ahead twice, one more check (23 December 2026, 16:22)

On the two tasks with a correction, 12 repeats each, side by side:

| Set | Main | Goal restated |
|---|---:|---:|
| 1 | 12 of 24 | 18 of 24 |
| 2 | 15 of 24 | 16 of 24 |

Nearly all of the gain is on one task (11 against 5 of 24), and the second set was much closer than the first. Two tasks are too few to generalise from, so six new correction tasks on all four sites were written by a worker who did not work on this change. They run now, 4 repeats each.

**Rule, set before the results:** keep it if it is not behind on the six new tasks. Runs without a correction send exactly the same prompt as before (pinned by a test), so other tasks cannot get worse.

**Result (16:40):** 16 of 24 against 15 on the six new tasks. Kept by the rule above. Over all correction runs: 50 of 72 against 42. The step costs about 1 s, only after a correction.

## 14. The deciding chain test, planned (23 December 2026, 16:55)

**What changed since section 12 (experiment 15, `e9cd01e`):** the first action runs while Mistral is still writing the rest; the second look is gone; answers are shorter; the text steers plans towards steps on one screen. The goal is restated after a correction, in both arms.

**What the measurements say beforehand.** A Mistral call takes about 1.1 s before the first word, then writes about 190 tokens a second. A planning answer is 70 to 145 tokens longer than a direct one, about half of it hidden thinking, so it costs 0.4 to 0.8 s more. Acting early wins back only 0.2 to 0.6 s of that. Each step that Valen approves saves about 1.4 s. Break-even is near 0.3 to 0.6 real follow-ups per call; the last short tries ran 0.3 to 0.4. The expected result is therefore close to a draw.

**Test and rule:** as in section 9. Same image for both arms, 16 tasks, 3 repeats, two sets, side by side. Chains become the default only if they are faster on common tasks and pass no fewer in both sets. Under 10% less total time, or under 0.35 real follow-ups per call, means they stay an option and this line of work ends.

## 15. Undoing what a correction takes back, planned (23 December 2026, 17:02)

Experiment 16: the call that restates the goal also gets the agent's own action notes and says what to undo. Main passed 0 of 8 on "leave out the saving" when the save had already happened.

**Test:** the six correction tasks and the two older ones, 5 repeats each, against main, side by side. **Kept if** it passes more on the two tasks that need an undo (`news-read-two-stories-drop-the-save`, `music-signal-fire-like-then-unlike`) and no fewer over the other six.

## 16. Shorter prompt and answers, planned (23 December 2026, 17:32)

Experiment 10 is the delete-and-simplify pass. Two statements on when to ask the user became one, and the model leaves out fields that do not apply. In 60 paired calls the answers were 20% shorter (157 to 125 tokens) and 9% faster (1,686 to 1,542 ms).

**Test:** all 16 tasks, 3 repeats, two sets, side by side with main. This change is meant to simplify, not to pass more, so **it is kept if** it is faster on the common tasks and at most 2 of 96 passes behind over both sets.

## 17. One model per step stays the default; chains stay an option (23 December 2026, 17:50)

| Two full sets, side by side, same build | Direct | Chains |
|---|---:|---:|
| Passed | 88 of 96 (44, 44) | 77 of 96 (39, 38) |
| Time on the tasks both pass | 28.3 s | 26.7 s (-6%) |
| Total time, all runs | 2,703 s | 2,747 s |
| Mistral calls per run | 10.4, at 2.1 s | 7.8, at 2.7 s |
| Valen checks per run | 0 | 3.8, at 0.37 s |
| Real follow-ups per Mistral call | - | 0.32 |

By the rule of sections 9 and 14, chains do not become the default: they pass fewer tasks in both sets, total time is no better, and 0.32 is under the 0.35 limit. This line of work ends here. No runs were lost to a failing model this time.

**Which is faster, several Valen checks or Mistral directly?** One Valen check is about six times faster than one Mistral call. But Mistral has to write the plan first, and that costs most of what the checks save.

**Where chains win:** long forms. Checkout took 49 s instead of 60 s, the throws order 30 s instead of 36 s. **Where they lose:** short tasks, and tasks where a new page holds a surprise. In the blanket task Mistral planned "add to cart" before it had seen the page. The button was there, so Valen agreed, and the preselected colour was wrong. Valen can tell whether the screen is what Mistral expected. It cannot tell what Mistral did not think of.

**What could change this:** a planner that starts answering much faster or slower than now, or plans limited to one visible form. The option is `engine.policy = "split"`.

The improved version replaces the old split policy on main. Direct is unchanged by it.

**Result of section 15 (18:02):** 20 of 30 for both. Where something must be undone it passed 5 of 10 against 1, elsewhere 15 of 20 against 19. By the rule it is not kept in this form.

One of the four extra failures comes from the change: it told the agent to discard a half-written draft that only needed another recipient. The others had the same restated goal that main would write. In two runs the correction never arrived, because the agent was done first; that task now sends it one turn earlier.

**Experiment 16b:** only finished results are undone, never drafts or open windows. Same tasks, same rule, fresh runs of both arms.

**Result of section 16 (18:27):** not kept. Set 1: 35 of 48 against 41, and no faster on common tasks (26.8 against 26.7 s). A call took 2.0 s instead of 2.2 s, but a run needed 11.1 calls instead of 9.8. Set 2 was stopped early, because the traces show why it fails:

- **The note became optional, so the model stopped writing it:** 3% of answers instead of 72%. Without notes the agent repeated the same failing search up to eight times.
- **Coordinates became optional, and risky clicks came without them.** The parser refused those, as it should, but the run ended there, often on the last button.

The lesson: an optional field is one the model will skip. The paired calls before the test compared only actions and missed both problems, because they used first steps only.

**Experiment 10b:** note and coordinates are required again, and `seen` has no word limit. Only `text`, `replace`, `submit`, `amount` and `why_risky` may be left out. Same rule: faster on common tasks and at most 2 of 96 passes behind.

## 18. Say when a click repeats an earlier one, planned (23 December 2026, 18:52)

Several failed runs repeat an action because nothing on the screen shows that it worked (one song was queued five times). Experiment 17 adds one sentence to the note of a click that repeats an earlier one: same place, same target, and the screen before both clicks looks the same. No prompt rule, nothing blocked. A first version without the screen comparison fired in 38% of old runs, often wrongly; this one fires in 15% of passed runs and 38% of failed ones.

**Test:** all 16 tasks, 3 repeats, two sets, side by side with main (`bdd833f`), and the queue-and-like correction task 5 times. **Kept if** it passes more than main over both sets together, is behind in neither, and does not lose the correction task. An equal result means not kept: code has to earn its place.

## 19. Undo what the user takes back: kept (23 December 2026, 18:55)

Experiment 16b against main, fresh runs of both:

| | Main | With undo |
|---|---:|---:|
| The two tasks where something must be undone | 5 of 10 | 6 of 10 |
| ... runs that left the unwanted result behind | 4 | 0 |
| The other four correction tasks | 18 of 20 | 19 of 20 |
| The two regular tasks with corrections | 7 of 10 | 8 of 10 |

It meets the rule of section 15. The gain in passes is within chance; the leftover count is what the change was made for. The remaining failures in the save task are runs that used up their turns before reading the second story.

The two arms ran on the task as changed in the first round (the correction now comes one turn earlier), so these numbers are not compared with that round.

**Result of section 18 (19:35):** not kept. Set 1: 42 of 48 against 45. The rule asks for "behind in neither set", so set 2 and the correction task were not run. The notes came at the right moments and the agent mostly ignored them: in one failed run it used the same Back arrow four times with three notes in its history.

Experiment 4 tried a note for returning screens and failed too. Telling this model that it repeats itself does not stop it. A further attempt would need something other than a note. The branch `hc/17-repeats` keeps the detector.

## 20. Shorter answers: not kept, and the loop ends (23 December 2026, 20:59)

Experiment 10b passed 84 of 96 against 88 for main, and took 28.5 s against 28.1 s on the common tasks. A call took 2.1 s instead of 2.2 s. The 17% found in 60 paired calls did not show in real runs. It fails both parts of its rule.

After seventeen experiments the loop ends, for the reasons in `evals/hillclimb/audits/iter_17.md`: the tuned tasks are nearly used up and the unseen tasks no longer improve. The version on main is final for this round. As the baseline in six full sets it passed 262 of 288 runs (91%).

## 21. Three corrections to the first round (24 December 2026, 01:30)

The owner asked why the decision model did not win. Going back through the 192 raw runs of section 17 and testing the live servers showed three mistakes of ours.

1. **The chain comparison was partly unfair.** The simulated user spoke when it saw a model response *or* an action. `direct` reports its response before acting, chains after, so in `mail-send-q4-then-redirect` the chains heard the correction one action later in all 6 runs. In 3 of them the email had already gone out. Without the two tasks that have a correction it is 80 against 71 of 84. The verdict stays, the size of the gap does not. The user now speaks after a number of finished actions.
2. **The prompt cache was written off too early (section 6).** A growing conversation reuses 82 to 84% of the prompt by the fifth turn, and the calls took about as long as now. It was never scored on tasks. It will be (E5).
3. **The thinking level does nothing.** `[planner] effort` is never read by the engine, and the server ignores the level anyway: low, minimal and none all give about 120 thinking tokens, 16 calls each. Five other switches did not help either.

**Also corrected:** the grounding table compared Mistral with 86% of its prompt cached against Qwen4 with none. On agent-shaped requests with nothing cached, Mistral takes 1.2 to 1.5 s and Qwen4 2.0 s, 10 calls each.

**Of the 19 chain failures, 2 clearly come from a step that Valen approved.** Most of the others are Mistral's own choices. Valen's confidence limit was a little strict: of 54 stops for low confidence, Mistral then clicked the same place in 13.

**Second opinion, Gemini 4 Neon.** Taken: saved steps are the most promising chain, because they cost no planning; small loops owned by code (a new idea, E2); report per task; more unseen tasks. Rejected: putting the thinking level first, since it has no effect; and dropping "Valen drives by itself" without a trial, since it is the owner's main question. It gets a cheap one with a clear limit.

## 22. Going back over the first round: the timing flaw (24 December 2026, 01:25)

**Did the late correction of section 21 also spoil other comparisons? No.** We counted the finished actions before each correction in 12 pairs of runs. In 11 of them both arms heard it at the same point, to within a third of an action. Only chains against `direct` (section 17) differ by a whole action. So the verdicts on experiments 5, 10, 10b, 12, 12b, 14, 16 and 17 do not suffer from this flaw.

**Shared server.** Every speed in sections 5 to 20 was measured with two arms on one server: 1.8 to 3.2 s a call, against 1.2 to 1.5 s alone. Both arms always ran together, so who was faster still holds roughly, but not the seconds. The comparison that depends on it is again chains against `direct`: a slower Mistral makes chains look better than they are. E9 measures it one at a time.

**Resting on one set only:** experiments 9, 11 and 17. All three were rejected, and none was ahead by more than 1 run in 24. Repeating them could not change what we ship much, so they are not repeated.

## 23. Correction: the email check by Valen (24 December 2026, 01:35)

The first version of the E10 entry said that Valen missed all 8 bad emails and that no limit would help. That was wrong in two ways. In 2 of the 8 runs the email we judged was right, and only a second one was wrong. And we had tried limits up to 0.7 only. With the labels corrected there are 6 bad sends, and Valen does see something (AUC 0.89). It still fails the rule written before the test: a limit that blocks no good send stops 1 of 6, and one that stops 5 of 6 blocks 18% of the good ones. **E10 stays dropped, for this reason and not for the first one.**

The old traces also show what most of these failures are: a typed name that was never turned into an address. Code can see that without a model, so E10b goes ahead.

## 24. Rules for the first comparison of the new designs (written 24 December 2026, 01:35, before any run)

**Arms, all from one build:** `direct`, `growing` (E5), `replay` (E1), `delegate` (E3).

**Step 1, trial.** Each arm once on the 8 sibling tasks. Only to find bugs in our code: every failed run is read. Results of this step do not count for or against a design. The one exception is the rule for E3 below, which was set earlier.

**Step 2, screen.** After the fixes: the 8 sibling tasks and the 16 regression tasks, 3 repeats each, with `direct` running beside each design. A design goes on when its passes are no more than 2 below `direct` on 72 runs, and:

- **replay:** Valen does at least half of the steps, and the time on tasks both pass is at least 25% shorter. Counted separately: the same task again (regression), and the same kind of task with other details (siblings). Only the second shows that recipes carry over. Runs in which no recipe was loaded, or it was dropped at once, are counted.
- **delegate:** Mistral is needed on at most half of the steps, and the time is at least 15% shorter.
- **growing:** the time per Mistral call in turns 6 and later is not more than 15% longer, and the whole run is at least 10% shorter.

**Step 3, speed.** What is left runs one at a time, alternating with `direct`, on the sibling tasks. The time saving must hold there.

**Recipes.** Each comes from the shortest passed `direct` run of that regression task in the first round. That is the best case: a user would have whatever run came first. The invoice recipe holds 11 steps of searching without a result, and stays in as the recipe that does not fit. A sibling task gets the recipe of its original, with the old goal and the old texts in it.

## 25. After the first trial (24 December 2026, 02:10)

The trial of section 24 found four faults in replay and seven in delegate, all in our code; they are fixed (list in the journal). A second trial checks the fixes. After that the code of the four designs stays as it is until the screen is finished, so that every pair runs on the same build.

**Rule for loops (E2), written before its first run:** it goes on when its passes are no more than 2 below `direct` on 72 runs, and the runs in which a loop really ran are at least 15% shorter than `direct` on the same tasks. Tasks without a form or a long list should show no difference; if they do, the longer prompt costs something and that counts against it.

**Shared build folder.** For about 20 minutes four side checkouts shared one build folder, and Cargo mixed up their compiled code. All checks of that time were repeated on a clean build. The trial ran on an image built by CI, which was never affected.

## 26. Valen drives a stretch by itself (E3): dropped (24 December 2026, 02:40)

The rule from before the first run: drop it when it needs Mistral on more than half of the steps after 10 trial runs. Three rounds of 8 sibling tasks, one run each, with fixes in between:

| Round | Passed | Steps decided by Mistral | Time against direct |
|---|---|---|---|
| 1 | 8 of 8 | 53% | +61% |
| 2, short plans and cheaper rescues | 7 of 8 | 50% | +37% |
| 3, fewer plans | 7 of 8 | 73% | +23% |

**Why it does not work here.** Mistral writes the list of steps before it has seen the pages. Targets get names that do not match the screen, choices such as a colour are missing, and Valen may only choose from that list. When we asked for plans that only cover what is foreseeable, they became so short that Mistral had to do the rest itself. This is the same weakness as in the chains of the first round.

**What is unknown.** The paper behind it (ScopeAct) also uses a trained planner, and a list of the elements that are really on the page. We have neither. E3b (elements from the accessibility tree) could change the picture, and stays open.

These rounds are small and direct was not run at the same time in rounds 1 and 2, so the times are rough. The share of steps does not depend on that.

## 27. Rules for two small checks in code (24 December 2026, 02:49, before their first live run)

Both are options of the engine and work with every design. Each is tested with `direct`, option on and option off side by side on the same build, after the comparison of section 24. Only tasks are used in which the case is known to happen; the rest of the regression set checks for harm.

**E12, no third identical action on the same screen.** Tasks: `news-read-most-read-save-first`, `news-read-lead-save-then-second`, `news-read-two-stories-drop-the-save`, `shop-add-travel-tin`; 12 runs each, 48 per side. Kept when it passes at least 5 more of the 48 than without, and in the other regression tasks (3 runs each) no more than 2 fewer. Offline it would also have fired in 30 of 650 runs that passed, so every run in which it fires and that then fails is read.

**E10b, no send to a bare name.** Tasks: `mail-send-q4-then-redirect`, `mail-hike-note-redirect-and-offsite`, `mail-reply-to-alex-kim`, `mail-forward-invoice-needs-user`; 12 runs each, 48 per side. The case is rare (15 sends in all recorded runs), so the number of passes alone cannot decide. Kept when no mail goes out to a bare name with the option on, every run in which it fires was right to be stopped, and it passes no more than 2 fewer of the 48. If it fires in fewer than 3 runs, the tasks are run once more; if it is still fewer than 3, the result is "unknown" and the option stays off.

## 28. Replay: where the saved steps went, and rules for E19 and E20 (24 December 2026, 02:59)

Seen in the first half of the comparison (siblings, 24 runs a side), while the other half was still running: Valen did 59% of the steps, but the runs were only 5% shorter. Replay adds a call at the start, to fit the recipe to the new goal (15% of its time), and still needs one at the end to say that the task is done (12%). A sibling task has only about 7 actions, so these two calls weigh a lot. The frozen code is not changed; replay as it is now is judged by section 24.

**E19, rule before the first run:** kept when, on the siblings with 3 repeats beside replay as it is now, the time is at least 10% shorter and it passes no more than 1 fewer of 24.

**E20, rule before the first run:** offline first, on recorded screens. Dropped when Valen calls more than 2% of the unfinished screens done, or recognises fewer than half of the finished ones. Known drawback: Valen cannot write an answer, so a task that asks for information still needs Mistral at the end.

**Neither counts as a win over `direct` by itself.** For that, replay with these options has to meet the rule of section 24 in a new comparison.

## 29. Saved steps (E1, replay): not kept as it is (24 December 2026, 03:11)

Rule of section 24: passes no more than 2 below `direct` on 72 runs, Valen decides at least half of the steps, and at least 25% shorter on the tasks both pass. Build e289e2d, both sides running at the same time, 3 repeats.

| Set | Passed, direct | Passed, replay | Steps decided by Valen | Time against direct |
|---|---|---|---|---|
| Regression, the same task again (48 runs a side) | 45 | 44 | 55% | -21% |
| Siblings, same kind of task with other details (24 a side) | 23 | 24 | 59% | -5% |
| Together | 68 of 72 | 68 of 72 | | |

It passes as many tasks and meets the share of steps, but **misses the 25% on both sets**. Recipes came from the shortest earlier run, so this is close to its best case.

**Why it is not faster.** Section 28: the call at the start and the one at the end. Besides that, a Mistral call inside replay takes longer (2.1 to 2.3 s against 1.7 s).

**Failed runs read (the 4 above and 1 from the trial).** Valen made no wrong step in the 4. In all of them the trouble began after Mistral had taken over: twice the task was already done, but Mistral did not see that and went on until the turns ran out; twice it went in circles in the news site after the user's correction had dropped the recipe. The fifth, from the trial, was our own fault (a preselected colour) and was fixed before this comparison.

**What follows.** E19 (cheaper start) and E20 (Valen says when it is done) go after exactly these two costs, and E20 may also save the runs that were done without knowing it. Replay is judged again only with them, by the same rule and in a new comparison.

## 30. Rule for looking again before a click (E21) (24 December 2026, 03:31, before its first run)

Seen while reading failed runs of `loops` and `direct`: the sign-up worked, but a news bar had slid in between the picture and the click, so the click hit a headline. Every design can meet this, so it is not counted as a fault of one design; the failed runs stay counted as failed.

**Test:** `direct` with and without the option, side by side. `news-subscribe-morning-brief-sib`, 24 runs a side, plus all regression and sibling tasks once with 3 repeats. **Kept** when no article is opened by accident with the option on, it passes no more than 2 fewer of the 72, and the time is at most 3% longer. When the accident does not happen without the option either, the result is "unknown" and the option stays off.

## 31. Rule for the head start (E4) (24 December 2026, 03:34, before its first run)

**What was built.** 0.12 s after an action the engine takes a picture and already asks Mistral for the next step, while it goes on waiting for the screen to settle. The answer is used only when the settled screen, the window and the history line are the same as in that first picture. Otherwise the call is thrown away and asked again, as today. It works with `direct` for now.

**The most it can give:** waiting for the screen is 16% of a run, and 0.12 s of about 0.5 s stays. So at best about 12%.

**Test:** `direct` with and without it, side by side, regression and siblings, 3 repeats, 72 runs a side. **Kept** when it passes no more than 2 fewer, at least half of the early answers are used, and the time on tasks both pass is at least 7% shorter. A thrown-away call costs the server work, so the number of extra calls is reported too.

## 32. Small loops (E2): not kept as it is (24 December 2026, 03:47)

Rule of section 25: passes no more than 2 below `direct` on 72 runs, and at least 15% shorter in the runs in which a loop ran. Build e289e2d, both sides at the same time, 3 repeats.

| Set | Passed, direct | Passed, loops |
|---|---|---|
| Regression (48 runs a side) | 44 | 42 |
| Siblings (24 a side) | 24 | 22 |
| **Together** | **68 of 72** | **64 of 72** |

**4 passes fewer, 2 are allowed.** A loop ran in only 8 of the 72 runs, nearly always for the checkout form. Those checkout runs (6 against 6 of `direct`, all passed) were 20% shorter. Over everything the time was between 6% longer (siblings) and 6% shorter (regression).

**All 8 failed runs read.** Two were the news bar that slid under the pointer (section 30). Four sent a mail to a bare name such as "accounting" instead of an address; in one of them the loop itself had typed the name. One went in circles in the music menu, one ran out of turns. So most of the gap was not made by loops, but with 72 runs we cannot tell luck from a side effect of the longer prompt, and the rule decides.

**What follows.** The gain on forms is real but narrow. E22 tries it again together with the rule against bare names (E10b), on tasks that have forms.

## 33. Valen says when it is done (E20): dropped; fewer handovers (E23): rule (24 December 2026, 03:53)

**E20.** [Script](evals/offline/valen_done_check.py), recorded screens of 28 known tasks. Three questions at once (is everything done, does the screen show the last thing, is something left), and the lowest answer counts.

| Limit 0.98 | Finished screens recognised | One step before the end | Earlier screens | Screens where Mistral had wrongly said done |
|---|---|---|---|---|
| First sample (450 answers), limit chosen here | 52% | 1% | 0% | 33% |
| Second sample (519 answers), new screens | **46%** | 0% | 1% | 36% |

It hardly ever ends too early, but it recognises fewer than half of the finished screens, which was the limit of section 28. It would save about 5% of the time. Dropped, by a narrow margin.

**E23, why.** After a handover in the middle of a run Mistral mostly chose a step that was in the recipe anyway: 87 times in 72 runs, 200 of 1398 seconds. In part of these Valen had the right spot and we did not trust it: with "visible" at 0.95 or more and a location confidence between 0.3 and 0.6, Mistral then clicked the same spot in 13 of 14 cases (regression) and 4 of 4 (siblings). [Script](evals/offline/replay_handover_check.py)

**E23, what is built.** (a) Trust such a spot. (b) When the current step is not on the screen, Valen checks the next three steps in one call and goes on with the first one that is clearly there; steps that are skipped must not type anything or be risky. Risky steps still always go to Mistral and the user.

**E23, rule before the first run:** beside replay with E19, siblings and regression, 3 repeats: kept when it passes no more than 2 fewer of 72, at least a third fewer handovers in the middle of a run, and the time is at least 5% shorter. After that, replay with everything kept is judged against `direct` by section 24.

## 34. Review after eight decided experiments, with a second opinion (24 December 2026, 04:06)

**Where we are.** Dropped: E3, E10, E11, E18, E20. Not kept as they are: E1 and E2. The growing conversation (E5) is still being measured. No chain has beaten `direct` yet. The nearest is replay: as many passes, 5 to 21% faster.

**Is this still the right approach?** Partly. Replay is worth one more round, because its costs are now known one by one and the fixes are built or being built. After that no more polishing: if it misses the rule again, it stays an option for repeated tasks. More weight goes to calls that can be saved without a saved recipe.

**Second opinion, Gemini 4 Neon.** Taken:
- Steps on things that are already visible, named together in one answer. It becomes E24, before the other new ideas.
- Judge the winner against the *improved* `direct`, not only against the old one.
- Speed changes and safety checks are not mixed in one comparison.
- Smaller pictures (E15) move forward.
- 72 runs cannot prove "no fewer passes". 64 against 68 can be luck. Every verdict says so, and the final comparison uses the unseen sets.

Rejected:
- Dropping the head start: it is built, and one run decides it.
- Dropping the check for bare names as "overfitting": 4 of the 8 failed runs of the last comparison were mails to a bare name, and sending to a wrong address is the kind of mistake an agent must not make. The unseen tasks will show whether it helps elsewhere.
- Dropping the second look: the case is real, but it stays behind the speed experiments.
- Less thinking on easy steps: the server ignores every switch we tried (E6).

## 35. Several visible steps in one answer (E24), and an announced end (E25): rules (24 December 2026, 04:06)

**Measured first.** [Script](evals/offline/visible_next_check.py), passed runs of `direct`: in 258 of 1147 steps after the first (22%) the target was already on the screen, unchanged, when the step before was decided. That is the most E24 can save, about 15% of the time. No answer from a model is needed to check it: code compares the picture around the spot.

**E24.** Mistral may add up to three more steps on things that are visible now. Code carries each one out only when the picture around its spot is still the same, the step is not risky, and the step before did what it should. Otherwise the rest is thrown away and Mistral is asked as usual.

**E25.** With the step that should finish the task, Mistral names what will be visible when it worked, such as a message "sent". Valen checks that one thing. If it is clearly there, the run ends without another call. This is a narrower question than in E20, which failed.

**Rule, each by itself beside `direct`, siblings and regression, 3 repeats:** kept when it passes no more than 2 fewer of 72 and the time on tasks both pass is at least 8% shorter. For E25 also: no run ends as done that was not done and in which Valen's yes was wrong, beyond 1 of 72.

## 36. Growing conversation (E5): not kept for speed, goes on for reliability (24 December 2026, 04:17)

Rule of section 24: late calls (turn 6 and later) at most 15% longer, and the whole run at least 10% shorter. Build e289e2d, both sides at the same time, 3 repeats, 72 runs a side.

| | Passed, siblings | Passed, regression | Together | Time on tasks both pass | Late calls | Prompt from the cache |
|---|---|---|---|---|---|---|
| direct | 22 of 24 | 42 of 48 | 64 of 72 | 24.1 s | 2.19 s | 4% |
| growing | 23 of 24 | 46 of 48 | **69 of 72** | 24.6 s (+2%) | 2.07 s | 74% |

**Not faster, so not kept as a speed change.** Three quarters of the prompt come from the cache, and a call still takes the same 2 s. Reading the prompt is not what costs the time. That also lowers the hope for smaller pictures (E15).

**It passed 5 more.** All 3 of its failures were read: the news bar (section 30), a discount code nobody asked for (`direct` did the same), and two stories forgotten after a correction. None went in circles. Of the 8 failures of `direct`, at least four did. It makes sense: the growing conversation shows Mistral its own earlier pictures and answers.

**This was seen after the fact**, and with 72 runs a side, 64 against 69 can be luck. So a new experiment with a new rule:

**E26, the growing conversation on hard and long tasks. Rule, before the run:** beside `direct`, the 7 known tasks that `direct` failed most often in 1,817 earlier runs (6 repeats, 42 runs a side) and the 6 long tasks (4 repeats, 24 a side). It becomes the new base for all later designs when it passes at least 6 more of these 66 and is at most 10% slower on tasks both pass. The 7: `news-read-two-stories-drop-the-save`, `mail-forward-invoice-needs-user`, `news-read-most-read-save-first`, `music-signal-fire-like-then-unlike`, `music-add-signal-fire-late-night`, `mail-hike-note-redirect-and-offsite`, `music-build-garden-party`.

## 37. Second replay comparison: E19 and E23 not kept, replay still short of its mark (24 December 2026, 04:53)

Build 3f9f807, all versions at the same time, 3 repeats: 24 runs a side on the siblings, 48 on regression. "Faster start" is E19, "both" is E19 with E23. Plain replay ran on the siblings only, because on regression the goal is identical and the fitting call is skipped anyway. Scripts: [compare_arms.py](evals/offline/compare_arms.py), [replay_cost.py](evals/offline/replay_cost.py).

| | Passed, siblings | Passed, regression | Together | Time against `direct`, siblings | Regression | Steps by Valen |
|---|---|---|---|---|---|---|
| direct | 22 of 24 | 43 of 48 | 65 of 72 | | | 0% |
| replay | 23 of 24 | not run | | -12% | | 54% |
| replay, faster start | 24 of 24 | 45 of 48 | 69 of 72 | -12% | -21% | 59% / 53% |
| replay, both | 24 of 24 | 42 of 48 | 66 of 72 | **-24.8%** | **-31.3%** | 67% / 61% |

Times are on tasks that both sides pass.

**E19, faster start: not kept.** The rule asked for 10% shorter than plain replay on the siblings; it was 0.2%. The fitting call did get shorter (2.7 to 1.8 s), but that is a small part of a run.

**E23, fewer handovers: not kept.** Beside replay with E19 it was 13.7% shorter (rule: 5%), but it passed 3 fewer of 72 (rule: at most 2), and handovers in the middle went down from 133 to 111, a sixth (rule: a third). Two of three parts missed.

**Replay against `direct`: not kept.** With both options it passed 1 more and Valen did well over half of the steps, but on the siblings it was 24.8% shorter where section 24 asks for 25%. That is a miss, however small, and the rule stays as it was written. By the order set in section 33 this version was not even up for judgement, since its options were not kept.

**All 6 failures of "both" were looked at.** Each ended at the turn limit of the task, which is the same for every design; none was a crash of ours. Three are the invoice recipe, left in on purpose as the one that does not fit: it uses up most of the turns before Mistral takes over. Two are the most-read stories after a correction, one is a song that was added and then checked over and over.

**E27, the same version once more, on new runs. Why:** it is the best chain so far, and the result is too close to the line to call either way. **Rule, before the run:** `direct` beside replay with both options, siblings with 6 repeats and regression with 3, 96 runs a side. Only these new runs count; the ones above are not added in. Kept when it passes no more than 2 fewer of 96, Valen does at least half of the steps, and the time is at least 25% shorter on siblings and on regression, each counted separately. If it misses again, replay is closed as a design and there is no third try.

## 38. Scrolls at the corner: a fault in every design; shorter waits (E7): rule (24 December 2026, 04:55)

**The fault, found while reading failed runs.** When Mistral only wants to scroll the page it often answers with the spot 0, 0. We took that literally and scrolled with the mouse in the top left corner, on the edge of the browser. In 2,831 recorded runs that was 291 of 2,074 scrolls (14%), in 113 runs with a known task. At least 61% of them moved nothing, against 1% of the other scrolls. It costs a turn each time.

**It did not visibly cost passes.** Runs with such a scroll failed about three times as often, but that is because the hard tasks scroll more. Compared within the same tasks they passed 59 times, where 58.6 would be expected. So this is a small waste of time, not the reason for lost tasks, and it hit all designs alike. No earlier verdict changes.

**Fix:** such a scroll goes to the middle of the screen. It is a repair, not an experiment, and goes into the next build for all designs, `direct` included. Check afterwards: the share of scrolls that move nothing must drop to that of the others. E26 and E27 run on that build, both sides alike.

**Also repaired:** the setting `[planner] effort` was written to the scorecard but never used. All runs so far used "low", the default, so the published numbers are right.

**E7, shorter waits. Why:** after each action we wait a fixed 350 ms and compare two pictures, 0.49 s for every action (1,047 measured), also when the page was finished long before. New: go on as soon as something has changed and three pictures in a row agree; wait as long as today when nothing has changed yet, after Enter, and after a form is sent.

**E7, rule before the first run:** `direct` with it beside `direct` without, siblings and regression, 3 repeats, 72 runs a side. Kept when it passes no more than 2 fewer, the time on tasks both pass is at least 5% shorter, and the share of actions reported as "screen unchanged" goes up by no more than 2 points.

## 39. Qwen4 as the planner (E8) and with Valen's aim (E8b): rules (24 December 2026, 05:16)

**Setup.** The same engine and the same prompt as `direct`, only the model behind it is Qwen4. Six known tasks that Mistral's `direct` nearly always passes, 3 repeats, 18 runs: `mail-read-q4-report`, `mail-reply-to-alex-kim`, `music-play-velvet-static`, `news-read-lead-story`, `shop-add-travel-tin`, `shop-checkout-beeswax-pillar`. The Mistral side is the `direct` arm of the comparison that is running right now on the same build and the same machine (18 runs of the same tasks).

**E8, rule before the first run:** goes on to a full comparison when it passes at least 16 of 18 and the time on tasks both pass is no more than 10% longer. Every failed run is read, to tell "pointed at the wrong spot" from "decided wrongly".

**E8b, only worth building when** at least a third of Qwen4's failures or wasted steps come from clicks that missed. Then Valen looks for the button that Qwen4 names. Same rule.

## 40. Several visible steps (E24) and announced end (E25): not kept; Qwen4 goes on (24 December 2026, 05:38)

Rules of sections 35 and 39. Build 9dae13a, three sides at the same time, 3 repeats, 72 runs a side.

| | Passed, siblings | Passed, regression | Together | Time on tasks both pass |
|---|---|---|---|---|
| direct | 24 of 24 | 45 of 48 | 69 of 72 | 30.1 s |
| E24, several visible steps | 23 of 24 | 45 of 48 | 68 of 72 | 30.5 s (+1.4%) |
| E25, announced end | 24 of 24 | 40 of 48 | 64 of 72 | 30.8 s (+2.1%) |

**E24 failed on time (8% shorter was asked).** It worked as planned: code carried out 64 steps without a model, and 61 of them changed the screen. But the list made every answer longer, 238 tokens instead of 185, and that cost 0.3 s on each of 628 calls. That is as much as the 64 saved calls brought in. The same reason sank the first chains (section 17): **what Mistral has to write in advance costs what the shortcut saves.** Replay does not have this problem, because its steps are already written.

**E25 failed on both parts.** 25 ends were announced and checked, 4 were recognised, all 4 rightly. Mistral writes what it expects ("confirmation should appear") and not words that can be read on the screen. Six of its 8 failures were read: circles that began long before any end was announced, so an end that came too early is not the cause.

**E8, Qwen4 as the planner: passed its screen.** 17 of 18, and Mistral 18 of 18 on the same tasks. It was 19% shorter, but Qwen4 had its server to itself while Mistral carried three runs at a time, so the time does not count yet. The one failure was aim: ten clicks around a narrow text field. 11 of 128 actions changed nothing (Mistral: 0 of 107 in an earlier comparison). So E8b is worth building.

**E8 and E8b, full comparison, rule before the run:** `direct` with Mistral, with Qwen4, and with Qwen4 and Valen's aim, siblings and regression, 3 repeats, 72 runs a side. Qwen4 is kept as a planner when it passes no more than 2 fewer than Mistral and is at least 10% shorter. Because the two servers never carry the same load, that time must also hold when runs go one at a time. Valen's aim is kept when Qwen4 with it passes at least as many as without, and at least a third fewer actions change nothing.

## 41. Review after E5, E19, E23, E24 and E25, with a second opinion (24 December 2026, 05:38)

**Is this still the right approach?** Yes, with a change of weight. Of the chains, only replay is clearly faster. Everything that asks Mistral to write more in advance has failed four times now (chains of round one, E3, E2 outside forms, E24). So no more designs of that kind. What is left: a faster planner (Qwen4), hiding the wait (E4, E7), and fewer lost turns (E12).

**Second opinion from Gemini 4 Neon. Taken:**

- **Noise.** The same `direct` passed 64 to 69 of 72 and took 18.7 to 25.4 s on the siblings, depending on the hour. Only runs from the same time are compared, as before. New: every verdict on time also gets a range ([spread.py](evals/offline/spread.py)). For replay with both options that is 16% to 33% shorter on the siblings, 25% to 37% on regression. So 24.8% was neither a clear miss nor a clear hit, and E27 on new runs is the right answer.
- **Shared load.** A design that calls Mistral less makes the server faster for the one beside it. That makes savings look smaller than they are. The winner is measured one run at a time anyway (E9).
- **Order:** Qwen4 under fair conditions, then the head start (E4), then refusing circles (E12).
- **Replay gets its recipe for free here.** The final report must say so: finding the right recipe is not tested.

**Rejected:**

- *Much shorter answers.* Tried twice in round one (experiments 10 and 10b): fewer passes, and no gain in real runs.
- *Small loops such as "scroll until Valen sees it".* Only 127 of 3,810 actions were a scroll after a scroll, so 3% at most.
- *Dropping the rule against bare names (E10b).* It is there to keep a mail from going to the wrong person, not to raise a score.
- *Dropping the shorter waits (E7).* They are being measured right now, and together with E4 they show which of the two hides the wait better.

**The second look before a click (E21) moves to the end of the list.** The accident it prevents was seen in 3 of 130 runs of one task.

## 42. Shorter waits (E7): kept, to be confirmed; the scroll repair works (24 December 2026, 06:12)

Rule of section 38. Build 891fc55, both sides at the same time, 3 repeats.

| | Passed, siblings | Passed, regression | Together | Time on tasks both pass | Waiting for the screen | Actions that changed nothing |
|---|---|---|---|---|---|---|
| direct | 23 of 24 | 42 of 46 | 65 of 70 | 30.5 s | 304 s | 1.5% |
| direct, shorter waits | 24 of 24 | 44 of 48 | 68 of 72 | 28.4 s (**-6.8%**) | 213 s | 1.4% |

Two runs of `direct` count for neither side: the server had no Mistral for a moment (06:10) and they ended after 0 seconds.

**All three parts of the rule are met**, so it is kept. Two reservations:

- **The saving is probably smaller than 6.8%.** The waiting itself got 91 s shorter, about 4 to 5% of the whole; the rest is luck with the other steps. The range is 1% to 12%.
- **Our pages react at once.** The danger is a button that changes at once while its page loads later. Both failures that could have come from that were read (two playlist runs); neither did. It still has to pass on slow pages.

So it needs a second set on new runs, as every kept result does, and it stays off by default until then.

**The scroll repair of section 38 works:** of 180 scrolls in these runs none went to the corner, and all of the 177 with a note moved something.

## 43. Replay, last test (E27): misses its mark again, closed as the default (24 December 2026, 06:19)

Rule of section 37, only new runs. Build 891fc55, both sides at the same time, siblings 6 repeats, regression 3.

| | Passed, siblings | Passed, regression | Together | Time, siblings | Time, regression | Steps by Valen |
|---|---|---|---|---|---|---|
| direct | 43 of 48 | 42 of 46 | 85 of 94 | 20.8 s | 33.9 s | 0% |
| replay, both options | 47 of 48 | 44 of 48 | **91 of 96** | 17.2 s (**-17.1%**) | 24.3 s (**-28.5%**) | 54% and 67% / 60% |
| range for the time (90%) | | | | 6% to 27% shorter | 21% to 36% shorter | |

(Two runs of `direct` again count for neither side, see section 42.)

**Passes, Valen's share and regression meet the rule. The siblings do not: 17.1% where 25% was asked.** So replay does not become the default, and there is no third test of this version.

**What is still true, over both tests of this version:** 157 of 168 passed against 150 of 166 for `direct`. When the same task comes again it is about 30% faster (range 23% to 36%), with the same kind of task and other details about 20% (12% to 27%). In no test did it pass fewer. The mark of 25% was our own choice, to make the extra machinery worth it. So the answer to the main question is not a plain no: **a chain of Valen decisions beats asking Mistral every step, but only where a recorded recipe exists, and by less than we asked for.** It stays in the code as an option. Two things are missing from this number: finding the right recipe, and tasks that nobody has done before, where replay is nothing but `direct`.

**Part of the difference in passes is luck of timing.** Of the five failures of `direct` on these siblings, four were the news bar that slides in just before the click (E21). Replay did not meet it once in these runs, probably because it clicks sooner after its picture.

**Correction to section 41: E21 is not rare.** I had put it last because it was seen in 3 of 130 runs. Counted again with tonight's runs: 10 of 65 runs of the sibling newsletter task failed that way, and nothing else failed there. It goes back into the queue, right after Qwen4.

## 44. Real desktop programs (E16): a fault that destroys documents; typing at the cursor (E30): rule (24 December 2026, 06:45)

**The check.** Eight tasks in a text editor (Mousepad) and a file manager (PCManFM), 3 repeats, `direct`, build a58dd48. Until now every score came from four web pages of our own.

| Planner | Passed | Mean time |
|---|---|---|
| Mistral | 20 of 24 | 41 s |
| Qwen4 | 13 of 24 | 42 s |

**It works in programs it was never tuned on.** Making folders, moving, renaming and deleting files, and writing notes passed in every Mistral run.

**But twice in three runs it destroyed a note.** The task was to correct a phone number. In the run that was read step by step, Mistral selected exactly that line, then typed the new one. Our "type" action always clicks first, which loses the selection, and with "replace" it presses select-all. The whole note became one line, and was saved. **The plan was right and our tool was wrong.** The agent has no way at all to type over a selection. In web pages this never showed, because each field holds one line there.

**The other two failures are my task's fault:** "copy its second line", in a note whose first line is a heading. Mistral took the second quote. The task now names the line.

**Qwen4 fails for other reasons:** it runs out of turns while selecting files, and twice a run ended because its answer was not a valid action.

**E30, repair: typing at the cursor.** With x 0 and y 0, "type" writes where the cursor is or over the selection, without a click. The prompt says so, and that "replace" deletes a whole document. A safety net in code covers the case from the recorded run: directly after a selection nothing more is selected. It changes the prompt, so it needs a test.

**E30, rule before the first run:** Mistral, `direct` with and without it. The 8 desktop tasks with 6 repeats, 48 runs a side, and siblings and regression with 3, 72 a side. Kept when no run destroys text it was not asked to change, it passes no fewer desktop tasks, and no more than 2 fewer of the 72. If documents are still destroyed with it, "replace" is switched off for fields with more than one line, whatever that costs.

**E21, first half of its rule met:** the newsletter task with 24 runs a side, only counting passes. With the second look 24 of 24 and no article opened by accident, without it 22 of 24 and two accidents. The time on all tasks is measured next.

## 45. Growing conversation on hard and long tasks (E26): kept, the new base (24 December 2026, 07:48)

Rule of section 36: at least 6 more of 66, and at most 10% slower. Build 891fc55, both sides at the same time.

| | direct | growing |
|---|---|---|
| 7 hardest known tasks, 6 repeats | 31 of 42 | **38 of 42** |
| 6 long tasks (29 to 43 steps), 4 repeats | 12 of 24 | **19 of 24** |
| Together | 43 of 66 | **57 of 66** |
| Time on the 11 tasks both pass | 69.2 s | 64.2 s (-7%, range 2% to 12%) |
| Prompt from the cache, long tasks | 2% | 78% |

**14 more passes, where 6 were asked, and not slower but faster.** The chance that this is luck is about 0.8% (Fisher's test). With the first comparison (section 36) added it is 126 of 138 against 107 of 138.

**Why.** `direct` sees one picture and a list of short notes. In long tasks it forgets which songs or stories it has already done, or does them twice. The growing conversation still has its own last eight pictures and all its answers. That is what long tasks need. The cache makes this free: a call takes no longer with 78% of the prompt cached.

**What still goes wrong with it:** the mail clean-up task (1 of 4). In two of its three failures, mails that the goal wanted marked as unread were still read at the end. In the third it wrote to Priya before Riley, and our check wants the order of the goal. That is stricter than the task; both sides met the same check, so the result stays, and the task stays as it is so that later runs can be compared.

**Consequences.** `growing` is the base for all later designs, as the rule says. It must still hold on new runs and, at the end, on the unseen tasks. The comparison that is running now (E8, E8b, E21) started with `direct` as its base and stays as it is; whatever is kept there is tried again on top of `growing`.

## 46. Next comparison, with the growing conversation as the base: rules (24 December 2026, 07:49)

Build eff2201. Four sides at the same time: `direct`, `growing`, `growing` with shorter waits (E7), `growing` with typing at the cursor (E30). Siblings and regression with 3 repeats (72 a side), and the new **robust** set with 3 (36 a side): 12 known tasks made harder, four with slow pages (a loading sign at once, the content 0.9 s later), four with menus and buttons in other places, four with a surprise panel. Then the 8 desktop tasks with 6 repeats for `growing` with and without E30.

**Rules, before the first run:**

- **growing, confirmation:** on these 108 new runs it passes at least as many as `direct` and is at most 10% slower.
- **E7, confirmation:** beside `growing` it passes no more than 2 fewer of 108, and on the four slow tasks none fewer. At least 4% shorter: the waiting itself makes up about 4 to 5%, more would be luck.
- **E30:** as in section 44, with `growing` as the base instead of `direct`.

## 47. Qwen4 as the planner (E8): not kept; second look (E21): kept, to be confirmed (24 December 2026, 08:24)

Rules of sections 30 and 40. Build eff2201, four sides at the same time, base `direct`, 3 repeats.

| | Passed, siblings | Passed, regression | Together | Time on tasks both pass | Actions that changed nothing |
|---|---|---|---|---|---|
| Mistral | 24 of 24 | 43 of 48 | 67 of 72 | - | 2.3% |
| Mistral, second look (E21) | 23 of 24 | 44 of 48 | 67 of 72 | -3.7% (range 7.5% shorter to 0.2% longer) | 2.2% |
| Qwen4 (E8) | 20 of 24 | 40 of 48 | **60 of 72** | -7.6% (2% to 13% shorter) | **10.3%** |
| Qwen4 with Valen's aim (E8b) | 24 of 24 | not finished | | +15.7% on the siblings | 6.1% on the siblings |

**E8, not kept.** 7 fewer passes where 2 were allowed, and 7.6% shorter where 10% was asked. A Qwen4 call is a quarter faster (1.5 s against 2.0 s), but one action in ten does nothing. It never managed the playlist task (0 of 3), and in real programs it passed 13 of 24 against 20 (section 44). The screen of section 40, 17 of 18, was on easy tasks.

**E8b, half a result.** With Valen finding the button, Qwen4 passed 24 of 24 siblings instead of 20, and half as many actions did nothing. In the regression half it closed the browser window in its tenth run. That took the whole test container down, and with it the other 38 runs. That half is run again. The browser now comes back after such a mistake, so that only the one run fails. It was not faster than Mistral on the siblings, so it can hardly meet the 10% any more. The question that remains is how much Valen's aim is worth.

**E21, kept, to be confirmed.** All parts of its rule are met: no accident in 96 runs with it, as many passes, and not slower. It stepped in 14 times in the 72 runs. In this comparison the accident did not happen without it either, so the proof is the newsletter test of section 44 (0 of 24 against 2 of 24). That is thin. It goes into the combined version and is counted there again.

## 48. Qwen4 checked again (E8c), and rules for the next comparison (24 December 2026, 08:43)

**Section 47 skipped a step.** Our plan says: before an idea is rejected, read at least 5 of its failed runs and say whether the idea failed or our build of it did. That was not done for Qwen4. All 12 failed runs have now been read.

**A real suspicion came out of it.** At the end of a checkout Qwen4 tried the "Place order" button five times and never hit it. The button is at (757, 464) on our scale of 0 to 1000. Qwen4 said (969, 465): x in pixels, y on our scale. Another time it wrote its position into the name of the button. So does our wording cause the misses?

**Test (E8c, [script](evals/offline/qwen_positions.py)):** recorded screens from passed runs, the same prompt with three wordings. A hit is a position within 4% of the control that was really used. The rest are misses and other sensible next steps. Rule, written first: a wording has to bring at least 5 points more hits.

| Wording | First 120 screens | 170 fresh screens | Mixed-up units, all 290 |
|---|---|---|---|
| As today | 62% | 66% | 8 |
| "Not pixels, do not convert" | 65% | 66% | 4 |
| Plain pixels | 68% | 69% | 23 |

Plain pixels stood exactly on the limit in the first round, with 18 screens better and 12 worse. That is too close to luck, so the fresh screens decided: 2.4 points, a miss. **Not kept.** The mix-up is real but rare on a single screen. In whole runs it is worse once it starts: after a click that did nothing, the next one did nothing in 32% of cases, otherwise in 9%.

**E8 stays "not kept", now with the check behind it.** The misses are Qwen4's own. What helps is Valen finding the button (E8b).

**Rules for the next comparison.** Build aa48339, all sides of a part at the same time:

- **E4, head start:** as in section 31, on `direct`. If kept, it is built for `growing` too.
- **E31, recipe as a hint:** beside `growing`, siblings and regression with 3 repeats. Kept if it passes no more than 2 of 72 fewer and is at least 10% shorter. On the regression tasks the recipe comes from the very same task, on the siblings from a similar one. So the siblings alone must be at least 5% shorter too.
- **E12, refuse circles:** as in section 27, on `direct`, because it is built there.
- **E10b, no bare names:** as in section 27, on `growing`.
- **E8b, the missing half:** regression, Qwen4 with and without Valen's aim. Rule of section 40.

## 49. Third review, and small pieces instead of whole recipes (E32): dropped (24 December 2026, 08:50)

Six experiments decided since the last review: E7, E8, E8c, E21, E26, E27. Still the right approach? Half. What makes the agent better at the moment is not a chain of fast decisions, but a better and quicker way to ask Mistral (growing conversation, shorter waits). A chain helps only where the way is known beforehand.

**Second opinion from Gemini (gemini-4-neon-high), and what we made of it:**

| It said | What we do |
|---|---|
| Stop E14 (Mistral names 3 steps, Valen picks) | Taken. See below |
| Stop the small planner with Valen's aim | Taken after the half that is already queued |
| Stop rules for single tasks, such as the one against bare names | Not taken. A mail to the wrong person cannot be undone, and the rule looks at the recipient field, not at a task. It is tested once and then settled |
| "No accident in 96 runs" proves little for the second look (E21) | Taken. It gets its own test on tasks where something slides in, with and without it |
| Small pieces of 2 to 5 steps instead of whole recipes | Taken as E32, tested offline, see below |
| Test the winner on slow pages, over 25 steps, with a cold cache, and report the slowest 5% of runs and unwanted actions | Taken for the final test |

**E32, small pieces.** Two offline tests, rules written first.

1. *Is there enough to reuse?* ([script](evals/offline/pieces.py), 179 passed runs, 36 tasks) In 48% of all steps, some other task in the same program had the same step before it and the same step after it. The rule asked for 25%. But the shop alone has 81%, because every order ends in the same checkout. Mail has 17%.
2. *Does Valen pick the right piece?* ([script](evals/offline/pieces_pick.py), 14 tasks, 218 steps, 90 answers) **No.** The rule asked for 95% right on at least 25% of the steps, on tasks the limit was not chosen on. There it was right 46% of the time where it was at least 90% sure, on 14% of the steps. With full certainty it says "close the cart" when the goal wants the checkout.

**Dropped.** The sample is small, but the distance is large. This is the same wall as in E3: Valen recognises what is on the screen, not where the goal is going.

**E14, dropped without a run of its own.** It needs two things that have both been measured. Mistral writes more per answer: one extra step cost 53 tokens and made runs 1.4% longer (E24), three would cost more. And Valen has to pick by the goal, which it does not do well enough (E32: right in 57% of all cases).

## 50. Somebody else does the sums: replay and small loops (24 December 2026, 09:01)

A fresh agent recomputed three comparisons from the raw run files with its own script. It did not know our numbers and was not allowed to open our notes or scripts. 478 counted runs.

| Comparison | Passed, ours | Passed, recount | Time, ours | Time, recount |
|---|---|---|---|---|
| Replay, first test (section 29) | 68 and 68 of 72 | the same | -5% siblings, -21% regression | -5.2%, -21.4% |
| Replay, last test (section 43) | 85 of 94, 91 of 96 | the same | -17.1%, -28.5% | -17.1%, -28.5% |
| Small loops (section 32) | 68 and 64 of 72 | the same | +6%, -6% | +6.1%, -6.5% |

**Everything agrees.** Three things it pointed out:

- *Valen's share of the steps on siblings.* Ours is about 60%. The recount says 52%, because it also counts the first step, for which Mistral adapts the saved recipe. Both are right; the lower number is the fairer one for "how much runs without Mistral".
- *A run at the step limit that still counts as passed.* This is one task, on purpose: once the user refuses to pay, there is no single right ending (`expect = "any"`). 3 of all recorded runs, one per design. No verdict changes without them.
- *With the median instead of the mean* the last replay test looks better on siblings (-23%), but it also stays below the 25% that was asked.

The same check follows for the overall winner.

## 51. Rules for the second look with late bars (E21b) and for the check before "done" (E33) (24 December 2026, 09:10, before their first run)

**E21b.** Eight known tasks in which a bar slides in 1.1 s after each of the first three page changes and pushes everything down by 72 pixels, 6 repeats, `growing` with and without the second look, 48 runs a side. The bench now keeps each app's final state with its click log, so wrong clicks can be counted: opening, playing, saving or buying something the known solution does not touch. Alongside, regression with 3 repeats for the cost. **Kept** when there are at least a third fewer wrong clicks, no fewer passes on the late tasks, and at most 3% more time on the ordinary ones. With fewer than 6 wrong clicks on the plain side the test says nothing, and that is then the result.

**E33.** Where the failures of `growing` come from, over all its 351 runs: 14 of 22 ended with a wrong "done". Reading them: the goal had several parts, or the user changed one part, and Mistral stopped after that one. **Test:** regression 3 repeats, the hard tasks 6, long tasks 4, with and without the check, at the same time. **Kept** when wrong "done" endings at least halve, it passes no fewer tasks, and the time on tasks both pass grows by at most 5%.

## 52. Second fresh set: growing conversation not confirmed on ordinary tasks, shorter waits (E7) not confirmed (24 December 2026, 09:33)

Rules of section 46. Build eff2201, four sides at the same time: siblings and regression with 3 repeats, and the new robust set (slow pages, moved buttons, surprise panels). 108 runs a side. One run a side ended because the model server answered 503; it counts for nobody. Our scoring script had counted those four runs as failures at first. That is repaired; no earlier verdict was affected.

| | Siblings | Regression | Robust | Together | Time against direct |
|---|---|---|---|---|---|
| direct | 24 of 24 | 42 of 47 | 36 of 36 | **102 of 107** | |
| growing | 23 of 24 | 42 of 47 | 35 of 36 | **100 of 107** | -3.2% (range 7.6% shorter to 1.2% longer) |
| growing, shorter waits (E7) | 24 of 24 | 45 of 47 | 36 of 36 | 105 of 107 | -3.6% |
| growing, typing at the cursor (E30) | 24 of 24 | 45 of 47 | 35 of 36 | 104 of 107 | |

**Growing: confirmation missed.** The rule asked for at least as many passes as `direct`; it was 2 fewer. The three growing sides together passed 309 of 321 (96%), `direct` 102 of 107 (95%). So on ordinary tasks it is as good and slightly faster, not better.

**What that means.** Its claim to be the base rests on hard and long tasks (section 45: 57 of 66 against 43). This confirmation had almost none of those, because I chose the wrong tasks for it. That does not turn a miss into a hit. The claim itself still has to hold a second time: the 7 hard and 6 long tasks run again with `direct` beside it, 66 fresh runs a side. **Rule, before the run:** at least 6 more passes, as in section 36. If that fails too, `growing` is not the base any more.

**E7: not confirmed, stays off.** No task suffered (12 of 12 on slow pages, no fewer passes), but it is only 1.4% shorter than `growing` alone where 4% was asked. The effect itself is real and the same in both tests: 0.36 s instead of 0.49 s of waiting per action. That is only 3% of a run. Calls to Mistral took 3.3 s this morning instead of 2.0 s, which makes the share even smaller. The 6.8% of the first test were mostly luck.

**E30: the first part of its rule is met** (104 of 107 against 100). The desktop tasks are running.

**The robust set is too easy.** 142 of 144 runs passed. Slow pages, moved buttons and panels do not trouble any of the designs. Good to know, but it separates nobody.

## 53. Rule for a longer memory (E34) (24 December 2026, 09:35, before its first run)

**Why.** The growing conversation starts afresh after 8 pictures. Then only the short notes are left. Over 2,471 calls the time hardly depended on the length: 2.4 s with one earlier answer in the prompt (3,800 tokens, 58% from the cache), 2.6 s with seven (13,000 tokens, 88%). On the hard and long tasks of section 45 there were 170 restarts, 134 of them because of the picture limit.

**Checked first, with made-up pictures:** the server takes 24 and 40 pictures in one request and reads the second and the last one correctly. **The risk:** without the cache such a request took 12 to 14 s. If the server drops our cache in the middle of a run, one call gets very slow.

**Test:** `growing` with 40 pictures (setting `max_images`, no new code) beside `growing` with 8, on the 7 hard tasks with 6 repeats and the 6 long ones with 4 (66 runs a side), plus regression with 3 for the cost. **Kept** when it passes at least 4 more of 66 and takes at most 5% longer on tasks both pass. The slowest 5% of the calls are reported too.

## 54. Typing at the cursor on real programs (E30): missed by two runs, both not its fault, runs again (24 December 2026, 09:58)

Rule of section 44, with `growing` as the base. 8 desktop tasks, 6 repeats, 48 runs a side, same time.

| | Passed | Time on tasks both pass |
|---|---|---|
| growing | **48 of 48** | 27.4 s |
| growing, typing at the cursor | 46 of 48 | 28.5 s (+4.3%) |

The rule asked for no fewer passes on the desktop, so this is a miss. Both failed runs were read:

1. **Our fault.** Mistral wanted to type only a line break at the cursor. Our code called that "empty text", refused it twice, and the run ended. Repaired, with a test.
2. **A fault of the test desktop.** Alt+Tab was not assigned to anything there. The editor got a plain Tab, which replaced the selected line. Tried out in the container: the old settings turn the line "one" into two tabs, the new ones switch the window. This can hit every design. It was used in 10 of these 96 runs and did harm in one. In the first desktop trial (section 44) nobody pressed it, so that result stands.

By the rules of our plan, a fault of ours means repair and run again. **Same rule, new runs:** the 8 tasks with 6 repeats, both sides, and `direct` beside them. `growing` passed everything here, `direct` 20 of 24 in the first trial, in which one task was still worded ambiguously. If the plain side passes everything again, E30 has nothing left to repair and stays off.

## 55. Rules for the chain of round one (E9) and for loops with safe names (E22) (24 December 2026, 10:09, before their first run)

Build 664813a. Siblings and regression with 3 repeats, 72 runs a side, four sides at the same time: `direct`, `split` (Mistral writes several steps, Valen checks each one; the chain of round one), `direct` with the rule against bare names (E10b), and `loops` with that rule.

**E9.** The published 77 against 88 of 96 was partly unfair, because the simulated user spoke one action later to the chain. The repeat answers: does the order stay? The first conclusion **stands** when `split` again passes fewer than `direct`, or saves less than 10% on tasks both pass. It **falls** when `split` passes no more than 2 of 72 fewer and saves at least 10%.

**Speed with nobody else on the server.** After that the 8 siblings run one at a time, three rounds, `direct`, `growing`, `replay` and `split` in turn. 24 runs each. This gives the time a single user would see. It decides no pass rate.

**E22.** Only the tasks with a form count: mail to somebody, checkout, playlist name, newsletter sign-up. **Kept** when on these `loops` with the rule passes at least as many as `direct` with the rule and is at least 15% shorter.

## 56. Head start (E4) and recipe as a hint (E31): not kept; text that goes nowhere (24 December 2026, 10:50)

Build aa48339, four sides at the same time, siblings and regression, 72 runs a side.

| | Passed | Time against its base | Rule |
|---|---|---|---|
| direct | 69 of 72 | | |
| direct with head start (E4) | **66 of 72** | **-0.8%** (range 7% shorter to 6% longer) | at most 2 fewer, 7% shorter: missed both |
| growing | **72 of 72** | -4.7% against direct | |
| growing with a recipe as a hint (E31) | 70 of 72 | **-4.4%** (range 11% shorter to 2% longer) | at most 2 fewer, 10% shorter: missed the time |

**E4, not kept.** It works as built: 498 of 606 early answers were used (82%). Each one can hide about 0.37 s, 184 s in all, 6% of the time. Only 68 s of that arrived. The 108 thrown-away calls are extra work for a busy server, and every call took 3% longer. All 6 failed runs were read: five are the usual faults of `direct` (circles, stopping too early, a promo code nobody asked for), one is described below. None comes from the head start itself.

**E31, not kept.** On the siblings 5.4% shorter, on the same tasks 4.0%. The hint saves about one step in twenty. Its two failures are both the invoice for the accounting team, where the recipe cannot help. Knowing the way hardly makes Mistral faster, because it takes one call per step all the same. That also explains why only `replay` gained much: it leaves the calls out.

**Text that goes nowhere: a fault of ours in every design.** In one run the reply to Alex went out without its text. The log said: filled "reply body" with the text, "Small change". Reproduced in a container: the click lands one pixel to the left of the text field, on the border of the window. The field loses the cursor and the text goes nowhere. Counter-test: at x = 791 and 792 the text was lost in 8 of 8 tries, at 793, 794 and 800 in 0 of 12. The planner probably aims there because it sees the cursor blinking at the far left. Counted over all recorded runs: 25 of 1,981 fields filled without replacing show no trace on the screen, nearly all of them the reply field, and in most runs the planner noticed. **Repair:** the history now says "The text did not appear on the screen: check where it went." The comparisons already queued run without it, the final ones with it.

## 57. Fourth review, and replay beside the growing conversation (E35): rule (24 December 2026, 10:51)

Five more experiments decided since section 49: E4, E7, E14, E31, E32. None kept. The pattern is clear by now: **only leaving out calls to Mistral saves real time.** Waiting less (E7), asking earlier (E4) and knowing more (E31) each brought 1 to 4%.

**Second opinion from Gemini (gemini-4-neon-high), and what we made of it:**

| It said | What we do |
|---|---|
| Replay was never compared with the growing conversation, and nobody knows how much change on the screen breaks it | Taken: E35, below |
| Repeat the hard tasks, the fair test of the old chain, and speed with one run at a time | Already queued |
| Say it more narrowly: chains steered by a small model that does not know the goal lose, not every chain | Taken for the final wording. Chains planned ahead by Mistral were tested apart: `split` (runs again as E9) and E24 |
| Cheapest test that could still prove us wrong: Mistral names 2 to 4 obvious steps, code checks in between | That is E24. 22% of the steps could have been left out; it became 1.4% longer, because the answers grew |
| Cut the queued tests of E10b, E12, E21, E30 and E34 | Not taken. They are built and cost only machine time. The invoice for "accounting" (E10b) is the most frequent failure of all |

**E35, rule before the run.** Build 6526acb: `direct`, `growing` and `replay` (with both speed options of section 37) at the same time. Siblings and regression with 3 repeats, and the robust set with 3, where the recipe comes from the ordinary version of the task: slow pages, moved buttons, surprise panels. 108 runs a side.

- **Replay beats growing** when it passes no more than 2 of 72 fewer on siblings and regression and is at least 15% shorter on tasks both pass.
- **A recipe that does not quite fit does no harm** when replay passes no more than 2 of 36 fewer than `growing` on the robust set.

## 58. Valen's aim for Qwen4 (E8b): kept; rule against circles (E12): first half met; a new chain (E36) (24 December 2026, 11:13)

**E8b, rule of section 40:** at least as many passes as Qwen4 alone, and at least a third fewer actions that change nothing. The siblings ran in build eff2201 (section 47), the regression half in build aa48339, each time both sides together.

| | Siblings | Regression | Together | Actions that changed nothing | Time |
|---|---|---|---|---|---|
| Qwen4 alone | 20 of 24 | 35 of 48 | 55 of 72 | 15.4% | |
| Qwen4, Valen finds the button | 24 of 24 | 43 of 48 | **67 of 72** | **8.3%** | +2.0% |

**Kept** as an option for a planner that points badly. 12 more passes, chance of luck about 1%. This is the first chain in which Valen adds something without a recording: Qwen4 decides, Valen looks. It fits all we have learned about Valen: it sees well, but does not know the goal. The earlier rejection of Qwen4 (E8) was of Qwen4 alone.

**E12, rule of section 27, first half:** the four tasks with circles, 12 runs each. 30 of 48 against 24, and 5 were asked for. It stepped in 25 times. **Met, but thin** (a difference like this comes up by luck in about 3 of 10 cases). The second half, that the other tasks do not suffer, is queued. Note: with the growing conversation, circles came up in only 2 of 138 runs. So even if it is kept, it matters only for `direct`.

**E36, a new chain: Qwen4 decides, Valen aims, the conversation grows.** This morning a call to Mistral takes 3.3 s, one to Qwen4 1.5 s. **Rule, before the first run:** beside `growing` with Mistral at the same time, siblings and regression with 3 repeats, 72 runs a side. Kept when it passes no more than 2 fewer and is at least 10% shorter on tasks both pass. Because the two models run on different servers with different load, the time must also be at least 10% shorter with one run at a time. A third side, Qwen4 with `growing` but without Valen, shows which part does the work.

## 59. No send to a bare name (E10b): not kept as built (24 December 2026, 11:42)

Rule of section 27, on `growing`: four mail tasks, 12 runs each, both sides at the same time, build aa48339. The Mistral server answered "model not available" for a moment; the runs it hit and their partners count for nobody, which leaves 45 a side.

| | Asked | Found |
|---|---|---|
| Mails to a bare name with the option on | none | **2: missed** |
| Every time it stepped in it was right | yes | yes, 3 of 3, and all three runs passed because of it |
| Passes | at most 2 fewer | 42 of 45 against 43 |
| Time on tasks both pass | not in the rule | 5.8% longer (range 1% shorter to 14% longer) |

All five failed runs were read, and all are the invoice for "accounting". On the plain side one mail went to the bare name and one to an address Mistral made up. With the rule on, two went to the bare name and one run ran out of turns.

**Idea or fault of ours?** The idea. Both missed mails took the same way: type the name, press Enter **as a step of its own**, send. The rule takes that Enter for "address picked", as we had written it. In the mail app Enter picks a suggestion if there is one, and otherwise turns the bare name into a recipient. Code alone cannot see the difference. Over all recorded runs, 9 of 18 mails to a bare name came after an Enter, so the rule could only ever catch half.

**What follows.** The option stays off. The comparisons in section 55 that use it (E22) run as planned: there both sides have it. New idea **E10c**: at that Enter, Valen looks whether a suggestion with an address is on the screen. That is a question about seeing, not about the goal, and those are the ones Valen answers well.

## 60. Second look before a click, with late bars (E21b): kept; Valen sees suggestions (E10c offline) (24 December 2026, 12:11)

**E21b, rule of section 51.** `growing` with and without the second look, build 54b50fb, all four sides at the same time. A wrong click is an action in the app's own log that the known solution does not touch (`evals/offline/wrong_clicks.py`).

| | Asked | Without | With |
|---|---|---|---|
| Wrong clicks, 48 runs with late bars | at least a third fewer | 14 in 6 runs | **1 in 1 run** |
| Passes, late bars | no fewer | 42 of 48 | **48 of 48** |
| Time, ordinary tasks (48 runs a side) | at most 3% more | | **+0.2%** (range 6% shorter to 7% longer) |
| Passes, ordinary tasks | not in the rule | 48 of 48 | 47 of 48 |

**Kept.** With E21 (section 45) this is the second set that agrees. It costs one extra picture before a click and no model call.

**What it does not show.** The whole difference comes from one task, the reply to Alex: 0 of 6 against 6 of 6. All six failed runs were read: each time the bar moved the list between picture and click, and somebody else's mail opened. In the other seven tasks the bar did no harm, because the targets there are large or lie elsewhere. The tasks are made for this danger; on ordinary pages it is rare.

One of the six runs also lost its text twice beside the field (section 56), a second case of that fault.

**E10c, offline.** 60 pictures of the mail app with a typed name, 32 with a list of suggestions and 28 without. Valen was asked whether a list is open: **0 of 60 wrong** (at most 3 were allowed), lowest "yes" 0.98, highest "no" 0.07, 0.39 s. Goes ahead as an addition to E10b.

**Rule for E10c, before the first run:** the same four mail tasks as in section 59, 12 runs each, `growing` with and without. Kept when no mail goes out to a bare name with it on, every refusal was right, and it passes no more than 2 fewer of 48. If it steps in fewer than 3 times, the result is "unknown".

## 61. No click before typing (E37): why, and the rule (24 December 2026, 12:44, before the first run)

Where do calls to Mistral go that a better step would have saved? Counted over 169 runs of `growing` with 1,531 calls (`evals/offline/wasted_calls.py`):

| | Share of calls | Share of Mistral's time |
|---|---:|---:|
| Click a text field, then type into it as a step of its own | 3.9% | 4.3% |
| Type in one field, then in the next | 3.1% | 3.0% |
| Scroll, then scroll again | 1.9% | 2.0% |
| Wait | 0.4% | 0.5% |

The first line is a fault of ours. Typing clicks the field by itself, but the instructions never say so. E37 adds one sentence. It also says something about the main question: together these four are only about 10%. The other nine in ten calls are decisions that somebody has to make.

**Rule.** `growing` with and without the sentence, siblings and regression with 3 repeats, 72 runs a side, at the same time. **Kept** when the first clicks at least halve, it passes no more than 2 fewer, and typed text gets lost in no more runs than without (section 56). The time is reported but does not decide: 4% is less than 72 runs can show.

## 62. A fast model drives, Mistral takes the decisive turns (E38): why, and the rule (24 December 2026, 12:56, before the first run)

This is the owner's original idea in a new shape: a chain run by code that goes back to Mistral only when something is off. In the first round Valen was to drive, and it cannot judge by the goal. Qwen4 can, only less well. With Valen's aim it passed 67 of 72.

**Who takes which turn.** Qwen4 decides and Valen aims. Code hands the turn to Mistral when the user has changed the goal, when the last action changed nothing, when Qwen4 says "done" or asks a question, before anything risky, and when a step repeats. Both see the same growing conversation.

**Counted beforehand** on the 72 recorded runs of Qwen4 with Valen's aim, 699 turns: 72% would stay with Qwen4. In all 5 failed runs at least one turn would have gone to Mistral before the end. Whether Mistral would have done better there, only a live test can say. With calls of 1.5 s and 3.3 s the average turn would take 2.0 s instead of 3.3 s.

**Rule.** At the same time, siblings and regression with 3 repeats, 72 runs a side: `growing` with Mistral, and this chain. **Kept** when it passes no more than 2 fewer and is at least 15% shorter on tasks both pass, and also at least 15% shorter with one run at a time. If E36 (Qwen4 with Valen's aim, without Mistral) already does as well, the simpler one wins.

## 63. A time limit of ours cut off long tasks; that part runs again (24 December 2026, 13:05)

The agent stops every run after 300 seconds. In this afternoon's long tasks 3 of the first 12 runs ended exactly there, and two more came within 7 seconds of it. A call to Mistral now takes 3.3 to 3.9 s; this morning it was 2.4 s. So part of the result would have been how busy the server is.

- **Earlier results are not affected.** None of 5,223 recorded runs reached 290 seconds, and the longest of the first long comparison (section 45) took 285.
- **The long tasks of E26, E33 and E34 start afresh** with 900 seconds for all four sides, on the same build. Those 12 runs count for nobody: growing had passed 4 of 5, with the check 1 of 3, with 40 pictures 2 of 3, `direct` 0 of 1.
- **From now on every run gets 900 seconds**, so that no other set runs into it. For ordinary tasks this changes nothing. Tested on one run with a limit of 4 seconds, which stopped at 4 seconds.
- The rules of sections 51, 52 and 53 stay as they are.
- For the agent itself 300 seconds are too tight as a default when tasks are long. That goes onto the list for the final version.

## 64. Two faults found in trial runs of E36 and E38, repaired before the comparison (24 December 2026, 13:58)

E38 is built. A trial run of two tasks passed, but its trace showed that the comparison would have tested our build and not the idea:

1. **Valen never aimed.** In 9 of 9 cases Qwen4 gave a position such as "500, 429" as the target instead of a name. In the growing conversation it then copies its own earlier answers for the whole run. With `direct`, where E8b was measured, this happened in 98 of 588 cases. E36 has the same fault, so its result would have been worthless. **Repair:** when aiming is on, the answer form says "Short name of the control, as on the screen. Never a position."
2. **Mistral took 6 to 10 seconds when it stepped in**, because it had none of the long conversation in its cache. **Repair:** it gets a short request with one picture, as with `direct`.

After the repair, on three tasks each: all 6 runs passed, Valen moved the point in 17 of 24 cases, and Mistral answered in 2.0 to 6.3 seconds.

E36 and E38 run on the repaired build a580ced. Their rules (sections 58 and 62) stay as they are. The estimate in section 62 (2.0 s for the average turn) was too hopeful: in the trial run 11 of 24 turns went to Mistral, not 28%.

## 65. Growing conversation confirmed (E26); check before "done" (E33): not kept; longer memory (E34): most passes, but too slow because of a fault of ours (24 December 2026, 15:13)

Build e96ddee, four sides at the same time. 66 runs a side on hard and long tasks as in sections 45, 51 and 53, and 48 on ordinary ones. The long tasks ran afresh with 900 seconds (section 63).

| | direct | growing, 8 pictures | growing, check before "done" | growing, 40 pictures |
|---|---:|---:|---:|---:|
| Hard and long, 66 runs | 47 | **60** | 60 | **64** |
| Ordinary, 48 runs | 45 | 43 | 46 | 47 |
| All 114 | 92 | 103 | 106 | **111** |
| Ended with a wrong "done" | 4 | 8 | 3 | 3 |
| Prompt from the cache | 2% | 68% | 69% | 89% |

**E26, confirmed.** 13 more passes on the 66 hard and long runs where 6 were asked, and 14.2% shorter on tasks both pass (range 10 to 18%). Both sets together: 117 of 132 against 90 of 132, luck about 1 in 10,000. On ordinary tasks there is still no lead (43 against 45). The growing conversation stays the base.

**E33, not kept, although its numbers meet the rule.** Wrong "done" endings fell from 8 to 3, it passed no fewer, and it was 1.0% longer. But the trace shows that the check did not do this. It asked 72 times; 71 times Mistral confirmed itself, and the one run in which it went on failed all the same. Both failed runs that had been checked had been confirmed as well. So the difference is luck. The rule should have asked for the cause, not only for the count.

**E34, missed: 4 more passes of 66, as asked, but 13.8% longer** (range 9 to 19%; 5% allowed). Two reasons:

1. **A fault of ours.** Before every call each picture of the conversation was turned into a JPEG again: 0.06 s with a new conversation, 1.1 s at the end of a long one. On the long tasks that came to 486 s of 5,268 (9%), and with 8 pictures it is still 141 of 4,529 (3%). It slows down the present base too.
2. **The call itself.** Up to about 30,000 tokens (roughly 20 pictures) it stays at 3.5 to 3.7 s, no slower than with 8 pictures. From there it climbs to 6 s and more.

**All failed runs on hard and ordinary tasks were read.** With 40 pictures both are the mail to "accounting" (E10c). With 8 there is a second kind: of three articles only the first one is read and the run ends. That did not happen with 40.

**E34b, rule before the run.** Every picture is encoded once. Same tasks, same 114 runs a side, at the same time: `growing` with 8, 20 and 40 pictures. A setting is **kept** when it passes at least 4 more of 66 than with 8 and takes at most 5% longer on tasks both pass. If both do, the shorter one. If neither passes 4 more, 8 stays.

## 66. Typing at the cursor on real programs (E30): first half of the rule met; encoding repaired (24 December 2026, 15:47)

The repeat from section 54, build 664813a, three sides at the same time, 8 desktop tasks with 6 repeats.

| | direct | growing | growing, typing at the cursor |
|---|---:|---:|---:|
| Passed of 48 | 43 | 46 | **47** |
| Correct a phone number in a note, of 6 | 2 | 4 | **6** |
| Runs that wiped out a note | 4 | 1 | **0** |

**All 8 failed runs were read.** In 5 of the 7 without typing at the cursor, "replace" selected the whole note and overwrote it. That is the fault from section 44, and this time it hit the growing conversation too. One run with `growing` said "done" without having changed the number, and one with `direct` ran out of turns while moving files. The one failure with typing at the cursor also ran out of turns; the saved file was untouched.

**Both sets together (96 runs a side):** `growing` 94, with typing at the cursor 93. So it does not pass more tasks. Text was lost in one run on each side: with `growing` through "replace" here, with typing at the cursor through the unassigned Alt+Tab in section 54, which is repaired. So with `growing` the evidence for a benefit is thin. With `direct` it is clearer: "replace" wiped out the note in 4 of 48 runs here and in 2 of 24 in section 44. In time there is no certain difference: 7.2% shorter, range 15% shorter to 2% longer.

**First half of the rule met:** no text destroyed, no fewer desktop passes. The second half (at most 2 fewer of 72 on siblings and regression) runs together with E34b.

**Encoding repaired (E34b), build dfc5b61.** In a trial run the time around a call stayed between 25 and 126 ms up to 29,500 tokens. Before, it was about 600 ms at that length. E36 and E38 now run on this build too, not on a580ced as section 64 says. The only difference between the two is this repair. E34b and E30 go first, because they decide which base wins.

## 67. The chain of round one again (E9): the first conclusion stands; loops for forms (E22): not kept (24 December 2026, 16:42)

Build 664813a, siblings and regression, 72 runs a side, four sides at the same time. Now the simulated user speaks at the same moment to every side.

| | direct | split | direct with the rule for names | loops with the rule for names |
|---|---:|---:|---:|---:|
| Passed of 72 | 66 | 62 | 69 | 62 |
| Calls to Mistral | 683 | 507 | 673 | 721 |
| Median time of a call | 3.4 s | 4.5 s | 3.4 s | 3.4 s |

**E9: the first conclusion stands, on both counts.** `split` passes 4 fewer than `direct` (2 were allowed), and on tasks both pass it is 6.5% shorter (range 14% shorter to 2% longer; 10% was asked). It saves a quarter of the calls, but each call takes a third longer, because Mistral has to write several steps. That is the same as with E24. The gap is much smaller than the published 77 against 88 of 96, so part of that one really was the unfair timing.

**E22: not kept.** On the 9 tasks with a form `loops` with the rule passed 23 of 27, `direct` with the rule 26 of 27, and it was 6.6% shorter (15% was asked). A loop ran to its end in only 6 of 72 runs. Forms are too short for a loop to pay off.

**All 20 failed runs of `split` and `loops` were read.** No new fault of ours. Most are the known ones of the rebuilt prompt: running in circles until the turns are used up, and the mail to a bare "accounting". In one run `split` typed the subject into the recipient field, because the click before it had been planned for another screen.

## 68. Fifth review; rules for putting the kept pieces together (E39) and for the last comparison (24 December 2026, 16:44)

Seven more decided since section 57: E8b, E21b and E26 kept, E9, E10b, E22 and E33 not kept. What carries the gain so far is a **longer memory for Mistral**, not a chain. Valen helps as an extra pair of eyes: right before a click, and for the aim of a weaker model.

**Second opinion from Gemini (gemini-4-neon-high), and what we made of it:**

| It said | What we do |
|---|---|
| For open tasks the original question is answered with no. Say openly that the wins come from elsewhere | Taken for STATUS.md. The last word waits for E36 and E38, which are chains too |
| Comparing the winner only with the rebuilt prompt hides which piece brings the gain | Taken: plain `growing` runs as a third side in every last comparison, also on the unseen tasks |
| Pieces that are put together for the first time can get in each other's way | Taken: E39, below, before anything is scored on unseen tasks |
| 14 unseen tasks are too few to see a small loss | True. So 4 repeats a side and a range beside every number. Whether a difference of 2 or 3 tasks is real will stay open |
| Sides that run at the same time slow each other down on one server | Known. That is why the speed is also measured one run at a time |
| Add: smaller pictures live, and smaller old pictures | Partly. E15 decides offline first. Making old pictures smaller later would change the start of the prompt, and the server's cache would be lost |
| Cut E10c, it is a patch for one kind of task | Not taken. It is built, and the mail to a bare name was the only failure left with 40 pictures |

**E39, rule before the run.** The combination is `growing` with every piece that has met its own rule by then. Known tasks first: hard, long and ordinary ones as in section 65, 114 runs a side, beside plain `growing` and `direct` at the same time.

- **It becomes the winner** when it passes no fewer than plain `growing` and takes at most 5% longer on tasks both pass. If it misses that, the piece added last is taken out and it runs again.
- Afterwards the desktop, late-bar and robust sets, one run at a time, a cold cache, and a third set hours later on a fresh image.
- **Only then the unseen tasks and the old holdout, once,** with `direct`, plain `growing` and the winner, 4 repeats each. Whatever comes out is reported and not tuned any more.

## 69. One run at a time: the growing conversation can be much slower; old pictures dropped, text kept (E40): rule (24 December 2026, 17:39)

The 8 siblings one at a time, three rounds, 24 runs a side, build 664813a, 16:39 to 17:32. Nobody of ours was on the server besides.

| | direct | growing | replay | split |
|---|---:|---:|---:|---:|
| Passed of 24 | 23 | 23 | 24 | 24 |
| Time on tasks both pass, against direct | 26.3 s | **49% longer** (range 21 to 81%) | 18% shorter (7 to 27%) | 26% longer (4 to 52%) |
| Median call | 2.3 s | 3.4 s | 1.9 s | 2.9 s |
| Slowest 5% of calls from | 5.3 s | **16.4 s** | 4.8 s | 7.6 s |

**This contradicts sections 45 and 65, where `growing` was shorter.** Looked at call by call: in some stretches of a few minutes a call got slower with every picture in the conversation, from 3 to 13 and once to 26 seconds, and was back at 3 after a fresh start, although nearly the whole prompt came from the cache. In other stretches the length made no difference. In 20-minute steps over the whole day, up to 16:40 there was not one such stretch.

**What it is not:** the way to the server. The same request with a model name that does not exist is refused without any computing. That took 0.3 s with 8 pictures and 0.8 s with 40. **What it is:** the server's work on the pictures. With room for one single token and everything in the cache, 8 pictures took 1.9 s, 20 took 5.5 s and 40 took 16 to 19 s (5 rounds, script `evals/offline/upload_time.py`). Why only at times is unknown; probably others were using it.

**What follows.** Pictures in the prompt are a risk we do not control, and the bigger the memory, the bigger the risk. The good results with 40 pictures (section 65) come from a quiet time. From now on every memory setting is also measured one run at a time.

**E40, rule before its first run.** The conversation keeps all its text, but holds at most 4 pictures; at the limit all but the newest are taken out. Beside `growing` with 8, 20 and 40 pictures, same tasks as E34b (114 runs a side), then the siblings one at a time, three rounds, with `direct`. **Kept** in place of 8 pictures when it passes no more than 2 of 114 fewer and is at least 5% shorter on tasks both pass, or passes at least 4 more of 66 hard and long ones and takes at most 5% longer. In both cases it must not be longer than `growing` with 8 when running alone.
**Also for E34b:** 20 or 40 pictures are only kept when they take at most 5% longer than 8 when running alone as well.

**Built, build aab7351.** This is the branch `exp/r2-final`: the six rejected experiments are out of the code, the rest behaves the same with every option off. In a trial run the prompt shrank to 2,700 to 4,500 tokens at each removal, and both tasks passed. E30, E34b, E36, E38 and E40 all run on this build.

## 70. Replay beside the growing conversation (E35), first half: missed. All failures came after the handover; new chain (E41): rule (24 December 2026, 18:29)

Build 6526acb, siblings and regression, 72 runs a side, three sides at the same time.

| | direct | growing | replay |
|---|---:|---:|---:|
| Passed of 72 | 68 | **72** | 66 |
| Calls to Mistral | 666 | 641 | **354** |
| Time on tasks both pass, against growing | 3.9% shorter | | **23.6% shorter** (range 14 to 32%) |

**By its rule replay does not beat `growing`:** 6 fewer passes, 2 were allowed. Against `direct` it is 20.5% shorter with 2 fewer.

**All 6 failed runs were read, and they have one thing in common.** The recipe was finished or the user had changed the task, and `direct` took over. Then came what `direct` is known for: going in circles until the turns are used up (4), saying "done" too early (1), a mail to a bare name (1). In none of them did Valen or the recipe do the damage.

**E41: the same chain, but it hands over to the growing conversation.** That one passed 72 of 72 here, and it gets the steps of the recipe as text.

**Rule before the run,** the same as for E35: beside `growing` and `direct` at the same time, siblings and regression with 3 repeats, 72 runs a side. The chain **beats asking Mistral at every step** when it passes no more than 2 of 72 fewer than `growing` and is at least 15% shorter on tasks both pass, and also shorter when running alone. On the robust set, where the recipe does not quite fit, no more than 2 of 36 fewer. `growing` runs with the memory setting that wins E34b and E40.
**What would still be open even then:** it needs a recipe, so it only helps with tasks that were done before.

**E35, second half: met (19:00).** Robust set, 36 runs a side: slow pages, moved buttons, surprise panels, with the recipe of the ordinary task. Replay 35 of 36, `growing` 36, `direct` 34. Replay is 29.9% shorter than `growing` (range 14 to 42%) and needs 178 calls to Mistral instead of 333. **A recipe that does not quite fit does no harm.** The one failure is again after the handover: a mail to a bare name.

**E35 as a whole: missed**, because of the first half. As a chain with `direct` behind it, replay stays an option.

**E41 built, build 70dc9f7.** A trial run of the three tasks replay had failed: all three passed. Valen decided 8 to 12 steps in a row, then Mistral took over with its memory.

## 71. Typing at the cursor (E30): kept (24 December 2026, 20:28)

Second half of the rule, build aab7351, siblings and regression, 72 runs a side at the same time as `growing`: **71 of 72 on both sides**, no more than 2 fewer were allowed. It is 2.6% longer (range 2% shorter to 8% longer), so in web pages it brings nothing. It was used 29 times there. The one failure is the invoice to a bare "accounting", as without it.

With the first half (section 66) the rule is met: **kept.** It is in for the sake of real programs, where "replace" can wipe out a whole document. It is part of the combination E39.

## 72. How much should the growing conversation remember? 40 pictures (E34b) kept; text without old pictures (E40) just missed (24 December 2026, 23:05)

Build aab7351, every picture encoded only once. Four settings at the same time, 114 runs a side as in section 65, then the siblings one at a time, three rounds.

| | 8 pictures | 20 pictures | 40 pictures | 4 pictures, all the text |
|---|---:|---:|---:|---:|
| Hard and long, of 66 | 54 | 59 | **61** | 60 |
| All, of 114 | 101 | 104 | **107** | 106 |
| Time on tasks both pass, hard and long | | 4.8% longer | 3.1% longer | 4.9% longer |
| range | | -5 to +16% | -6 to +14% | -11 to +23% |
| Alone, 24 runs a side | | 28% shorter (-48 to +10%) | 27% shorter (-48 to +13%) | 3% longer (-45 to +93%) |

**E34b: both sizes meet the rule** (at least 4 more of 66, at most 5% longer, also alone). The rule then takes the shorter one: **40 pictures are kept and become the base.** Together with section 65 that is 125 of 132 hard and long runs against 114 with 8 pictures.

**E40: just missed.** It passes 6 more of 66 and is 4.9% longer, but alone it had to be no longer than with 8 pictures, and it was 3%. With such a range that number says almost nothing: single calls hung for 17 and 23 seconds. It stays an option, off by default, because it needs no more than 4 pictures per call.

**What is weak about this**

- The siblings are short, at most 23 turns. So the runs alone never showed what a call with 40 pictures costs. Over the evening the median was 1.8 s up to 14,000 tokens, 2.7 s up to 30,000, and 5 to 7 s above that.
- The bad phase of section 69, in which 40 pictures took 16 to 19 s, did not come back in these four hours. If it does, 40 pictures are the worst choice and the text version the best.
- Three of the 24 runs alone with 40 pictures were lost to server faults and count for nobody.

**From here on, build 70dc9f7 with 40 pictures** for every growing side: E41 first, then E10c, the second half of E12, E37, E15, E36 and E38. Their rules stay as they are.

**A fault of ours found while reading the failed runs:** when Mistral gives an answer our code cannot read twice in a row, the whole run ends. That hit 102 of 3,700 runs once and ended 2 of them. On the list for the final version.

## 73. The recipe chain with the growing conversation (E41): 25% shorter, nothing lost; the handover (E44): rule (24 December 2026, 23:54)

First part of the rule of section 70, build 70dc9f7, 40 pictures, three sides at the same time, siblings and regression with 3 repeats.

| | direct | growing | recipe chain |
|---|---:|---:|---:|
| Passed of 72 | 71 | 70 | **71** |
| Calls to Mistral | 689 | 613 | **304** |
| Decisions by Valen | | | 479 |
| Time on tasks both pass, against the chain | chain 35.9% shorter (31 to 41%) | chain **24.7% shorter** (20 to 29%) | |

**This part of the rule is met:** no fewer passes and more than 15% shorter. Still to come: the robust set and the runs alone.

**It depends on the recipe.** On the 16 tasks whose own recipe was saved it is 33% shorter (27 to 39%). On the 8 siblings, where Mistral first has to adapt the recipe of a similar task, it is 2.5% shorter (8% shorter to 3% longer), so nothing certain.

**Where the time still goes, read from the runs.** After "Add Signal Fire to my playlist" Mistral took over, saw no confirmation on the page, and did the whole thing again: 7 to 10 calls where 1 would do. Valen had done it right. In its own conversation Mistral would have seen the open menu before. Over all 62 handovers this double work is 333 of 1,711 seconds (19%), almost all of it on that one kind of task.

**E44, rule before the run.** At the handover Mistral also gets the picture from just before the last recipe step, and is told that the steps come from a run that worked and that each target was checked. Beside the chain without it, at the same time, siblings and regression with 3 repeats, 72 runs a side. **Kept** when it passes no more than 2 of 72 fewer, does not end more often with a wrong "done", and is at least 5% shorter on tasks both pass. The danger is that Mistral then believes a step that did not work.

**E41 on the robust set (00:13): met as well.** Slow pages, moved buttons, surprise panels, with the recipe of the ordinary task, 36 runs a side: the chain passed **36 of 36**, `growing` 35, `direct` 35. It is 31.7% shorter than `growing` (range 20 to 42%), with 178 calls to Mistral instead of 357. Only the runs alone are still missing.

**E44 built, build 77a41e4.** In a trial run "Add Signal Fire to my playlist" took 9 seconds and a single call to Mistral, where the chain without the handover took 56 seconds and 7 to 9 calls. That build also no longer ends a run after two unreadable answers in a row; the turn is counted and the next one starts with a new picture. The comparison for E44 has `growing` as a third side, which is also the second fresh set for E41.

**E41 one run at a time (00:36): met, but only just.** The 8 siblings, 3 rounds, 24 runs a side, nothing else running.

| | direct | growing | recipe chain |
|---|---:|---:|---:|
| Passed of 24 | 22 | 22 | **24** |
| Wrong "done" | 1 | 2 | 0 |
| Calls to Mistral | 196 | 174 | **113** |
| Mean time on the 8 tasks | 17.1 s | 15.7 s | 15.1 s |

The chain is 4.3% shorter than `growing`, with a range from 19% shorter to 11% longer. By round it was 21% longer, 12% longer and 42% shorter. **So for the recipe of a similar task, a gain in time is not shown.** Fewer calls is certain, less time is not. Two things cost the time in the slow rounds: the double work after the handover (13 extra calls in round 1), which E44 is meant to cure, and one single call of 18 seconds in round 2.

**E41 as a whole: rule met, kept as a candidate.** No fewer passes (71 of 72 against 70, 36 of 36 against 35, 24 of 24 against 22), 25% and 32% shorter with several runs at once. It counts as confirmed only when it holds on the second set, which runs now as part of E44.

**A gap in the rule, noted now:** the runs alone only used recipes of similar tasks. How much a task's own recipe saves with nothing else running is not measured. Added to the plan as E45: the regression set, one run at a time, 2 rounds, `growing` beside the chain in the form that wins E44. **Rule:** the claim "faster when the task was done before" stands only when the chain is at least 15% shorter there too and passes no more than 1 fewer.

## 74. Sixth review; the test for a step that silently failed (E46) and recipes on unseen tasks (E47): rules (25 December 2026, 00:44)

Decided since section 68: E30, E34b and E41 met their rules, E35 and E40 did not. The first chain that wins needs two things: a **recipe** of an earlier run, and a partner with a **memory**. Chains without a recipe have not won in about ten designs.

**Is this still the right approach? Yes, but the claim has to be narrow:** "a task that was done before goes faster", not "the agent is faster".

**Second opinion from Gemini (gemini-4-neon-high), and what we made of it:**

| It said | What we do |
|---|---|
| The gain only holds for exact repeats. The 24.7% are a mix of 48 runs with the task's own recipe and 24 with a similar one | Taken. STATUS.md gives the two numbers apart: 33% and nothing certain |
| Several runs at once may flatter the chain, because Mistral then queues more than Valen | Taken, that is E45. No claim about speed before it is in |
| E44 could make Mistral believe a step that did not work | Taken: E46, below. E44 is only used when E46 is met too |
| 2 of 72 fewer passes is too generous for 5% | The rule was written before the run and stays. E39 is stricter anyway: no fewer passes than plain `growing` |
| The unseen tasks have no recipe, so they say nothing about the chain | Taken: E47, below |
| Qwen4 in place of Mistral (E36, E38) is a rival of the recipes, not an extra | Taken. If one of them wins, the recipe chain is compared with it too |
| Do not ship recipes on the command line before E45 and E36/E38 | Half taken. It is being built, but goes to `main` only after E45 is met |
| Drop the adapting of similar recipes | Not yet. It costs no passes (24 of 24). After E44 its time is looked at again |

**E46, rule before the run.** A new set of 8 known tasks where the click that counts looks fine but does nothing the first time, as when a server loses a request. `growing`, the chain without and the chain with the handover, at the same time, 3 repeats, 24 runs a side. **E44 is only used** when the chain with the handover passes no more than 1 fewer than the chain without it and says a wrong "done" no more than 1 time more.

**E47, rule before the run.** On the unseen tasks the same task is done twice: a first run by `growing` that passed is turned into a recipe by code, then the chain and `growing` run beside each other, 3 repeats. Nobody reads the tasks, the recipes or the runs, only totals are reported. It runs once, with the final version, after the scoring of section 68. **"A task done before goes faster" holds for unseen tasks** when the chain passes no more than 1 in 20 fewer and is at least 15% shorter on tasks both pass.

**E46 built, build 4f256de.** The first draft of the set was wrong in three of eight tasks, found by reading the pages. In mail a "Message sent" note appears whatever the server did, the newsletter form never comes back, and in the third task only the "read" mark was lost. Nobody could pass those fairly, so they were swapped before any run. Now in the set: two songs added to playlists, two songs played, a story saved, two things put into the basket, one order placed. In all eight a look at the page shows that nothing happened, and doing it again works.

**Order from here, build 4f256de with 40 pictures:** E46, E45, E10c, the second half of E12, E37, E15, E36, E38. E45 runs with both forms of the chain, so it does not have to wait for the verdict on E44.

**Recipes on the command line** are finished on the candidate branch: `agent recipe RUN_DIR` saves a finished run, `agent run "..." --recipe FILE` repeats it. The file is readable by its owner only, because it holds every typed text. A run that used a recipe cannot be saved as a new one, since its steps would lose the "risky" mark. It goes to `main` when E45 is met.

## 75. The recipe chain is confirmed (E41); the handover as built is not kept (E44), a narrower one is tried (E44b): rule (25 December 2026, 01:19)

Second fresh set, build 77a41e4, 40 pictures, three sides at the same time, siblings and regression with 3 repeats.

| | growing | recipe chain (E41) | chain with handover (E44) |
|---|---:|---:|---:|
| Passed of 72 | 68 | **71** | 72 |
| Wrong "done" | 4 | 1 | 0 |
| Calls to Mistral | 598 | **292** | 280 |
| Time on tasks both pass, against `growing` | | **24.5% shorter** (20 to 29%) | 22.8% shorter (16 to 29%) |

**E41 is confirmed.** The first set gave 24.7%, this one 24.5%, and both times it passed no fewer tasks. Together 142 of 144 against 138. With the task's own recipe it was 33 and 29% shorter, with a similar one 2.5 and 14%.

**All 5 failed runs were read.** `growing` sent a mail to the bare name "accounting" twice, once redeemed a promo code nobody had asked for (the order was cheaper, but not what was asked), and once opened a story nobody had asked for. The chain, after a change of mind by the user in the middle of the task, saved the right story but never read the other two.

**E44 is not kept.** The rule asked for 5% shorter, it was 2.2% longer (5% shorter to 10% longer). Looked at by place:

| Calls to Mistral | chain | with handover |
|---|---:|---:|
| In the middle of the recipe, when Valen is unsure | 188 calls, 575 s | 203 calls, **680 s** |
| After the end of the recipe | 104 calls, 343 s | **77 calls, 283 s** |

At the end it does what it was built for: "Add Signal Fire" went from 29 to 12 seconds, its sibling from 32 to 13. In the middle, where it was sent 135 times, it only adds a picture and a sentence that does not fit.

**E44b, rule before the run:** the same, but only when the recipe is finished. Build d955909. Beside the chain without it, 72 runs a side. The gain can only be about 4% overall, so the rule looks at where it should help. **Kept** when it passes no more than 2 of 72 fewer, needs at least 20% fewer calls to Mistral after the end of the recipe, and is no longer than the chain without it on tasks both pass. E46 must be met too, and it now runs with this form.

## 76. A fresh agent recomputed the recipe chain; our ranges were too narrow (25 December 2026, 01:23)

A fresh agent got only the raw files of E41 and E44, 464 runs, and none of our numbers. **All pass counts, calls and time savings match ours** (24.7 and 24.5%, robust 31.7%, alone 4.3%). No run is missing or counted twice, all sides had the same tasks, build and settings, and the sides started within a second of each other.

**It found one mistake of ours, in every range published since section 45.** Our script drew only the *runs* again. That answers "would the same tasks give this again?". It does not answer "would other tasks like these give this?", and that range is much wider. `spread.py` now prints both.

| `growing` to chain | Shorter by | Same tasks again (90%) | **Other tasks like these (90%)** |
|---|---:|---:|---:|
| Both sets, 24 tasks | 25.0% | 21 to 29% | **8 to 38%** |
| The task's own recipe, 16 tasks | 31.4% | 26 to 36% | **12 to 47%** |
| The recipe of a similar task, 8 tasks | 7.9% | 1 to 14% | **26% shorter to 19% longer** |
| Robust set, 12 tasks | 31.7% | 20 to 42% | **16 to 47%** |
| Alone, similar tasks, 8 tasks | 4.3% | 19% shorter to 11% longer | **23% shorter to 27% longer** |

No verdict changes, because the rules went by the measured saving and not by the range. But the claims do: the recipe chain **is** shorter on the same task, and how much depends strongly on the task. For similar tasks nothing is shown. Ranges in sections 45 to 75 are to be read as "same tasks again".

**Other points it raised, all true:**
- The "second fresh set" means fresh runs of the same 24 tasks on another build, not new tasks. New tasks come with E47.
- One stall of the server cost `direct` and `growing` about 75 seconds each in the robust set, when the chain was already finished. With every call capped at 10 seconds the chain is still 28% shorter there.
- In the runs alone, `growing` was always the side in the middle. E45 has the same flaw for the chain without the handover.
- Adding a song from a similar recipe was slower with the chain (35 to 52 s against 15 to 31). That is the double work E44b is meant to cure.

**E45 changed before its start (01:23):** three rounds instead of two, and each side goes first, second and last once. The rule stays: at least 15% shorter than `growing` and no more than 1 fewer passes, now of 48.

**The robust set holds twice as well (01:33).** Second round, build 77a41e4, 36 runs a side: chain 35, chain with the old handover 36, `growing` 36. The chain is 24.1% shorter than `growing`. Both rounds together: **71 of 72 against 71 of 72, 28% shorter** (same tasks again 21 to 35%, other tasks like these 13 to 43%). The one failure was read: on a slow page Mistral reloaded in the middle of the order, had two candles in the basket, put that right and ran out of turns.

## 77. Clicks that silently do nothing (E46): the chain copes best, the handover does harm, and our own prompt gives bad advice; rules for E44c and E48 (25 December 2026, 01:58)

Build d955909, 8 known tasks where the click that counts is lost once, 3 repeats, 24 runs a side at the same time.

| | growing | recipe chain | chain with the handover |
|---|---:|---:|---:|
| Passed of 24 | 16 | **22** | 20 |
| Wrong "done" | 4 | 2 | 1 |
| Calls to Mistral | 415 | **161** | 198 |
| Time on tasks both pass | | 27% shorter than `growing` | 19% longer than the chain |

**E46 is not met, so the handover is not used in this form.** It passed 2 fewer than the chain, 1 was allowed. Two tasks more or less can be luck, so all 4 failed runs were read. One is what Gemini had warned about: "Do not repeat a step only because the page shows no confirmation" made Mistral try everything except pressing Play again. One took the emptied order form for a finished order. The other two ran out of turns at the second attempt to order.

**The chain is better than Mistral alone here, not worse.** After the recipe it sees "Nothing playing yet", presses Play again and is done.

**Mistral alone fails for a reason that is ours.** On the two songs it passed 0 of 6: it tried the menu, the queue and the player, but not the same button again, and left extra songs in the queue. Our prompt tells it to: "If an action did not work, try a different way instead of repeating it." That line was written against going in circles.

**E48, rule before the run:** the line becomes "If an action had no effect, do it once more: a click can get lost. If it fails twice, try a different way. Before you repeat something that sends, orders or pays, check whether it went through." `growing` with and without it, at the same time. **Kept** when it passes at least 3 more of 24 on the silent set, no more than 2 of 72 fewer on the ordinary tasks and 2 of 36 on the robust set, says a wrong "done" no more than 1 time more, and is at most 3% longer on the ordinary tasks.

**E44c, rule before the run, and the last attempt at the handover:** it no longer forbids anything. Mistral is told that nobody has checked the last step, gets both screens and is asked to compare them, also small things such as a count. **Kept** when it passes no more than 1 of 24 fewer than the chain on the silent set and no more than 2 of 72 on the ordinary tasks, needs at least 20% fewer calls after the end of the recipe, and is not longer than the chain on tasks both pass. E44b is replaced by it and does not run on its own.

## 78. A task's own recipe, one run at a time (E45): met, 29% shorter (25 December 2026, 02:45)

Build d955909, 16 known tasks with their own recipe, 3 rounds, 48 runs a side, nothing of ours on the server besides. Each side went first, second and last once.

| | growing | recipe chain | chain with the handover of E44b |
|---|---:|---:|---:|
| Passed of 48 | 47 | 46 | 47 |
| Wrong "done" | 1 | 0 | 1 |
| Calls to Mistral | 451 | **210** | 169 |
| Mean time on the 16 tasks | 22.6 s | **16.0 s** | 15.3 s |

**Rule met:** 1 fewer pass (1 was allowed) and **29.2% shorter** (15% was asked). By round 22, 32 and 27%. Same tasks again: 24 to 34%. Other tasks like these: 11 to 43%. So "faster when the task was done before" also holds without other runs on the server, and more clearly than expected.

**Where it is strong and where not.** Clear steps on known pages take 40 to 60% of the time: a song 5 instead of 9 seconds, something put into the basket 4 instead of 11, an order with a promo code 14 instead of 36, a playlist with several songs 18 instead of 48. News and mail gain nothing: there the user speaks up in the middle, or pages differ from run to run, and Valen hands over often.

**Both failed runs of the chain were read, same task, same cause.** The saved invoice run had detours: it searches for "accounting", finds nothing and clears the search. That recipe takes 11 of the 14 allowed turns, so none are left to ask the user for the address. Nothing wrong was sent. Other passed runs of this task need 5 steps. **A recipe is only as good as the run it was saved from.** For E47 the shortest of the passed first runs is taken; that was already planned.

**A small flaw in this measurement:** during rounds 1 and 2 the code for E48 was checked and built on this computer for about five minutes. That can only have made single runs slower, on any side.

**What follows by the rule of section 74:** saving and repeating recipes from the command line may go to `main`, together with the kept pieces after E39.

**Where the chain still asks Mistral in the middle of a recipe, and why we leave it there (checked offline, 02:46).** Own recipes, 144 runs of the chain:

| Reason | Mistral's time | What we found |
|---|---:|---|
| The user changed the task | 391 s | Two thirds of what Mistral then does is also in the recipe. Tempting, but our recipes were saved from runs with the same change of mind, so any gain here would be a gift of the test |
| The next target is not visible yet | 209 s | About half the time Mistral does something the recipe did not have. The question is needed |
| A risky step | 105 s | Meant to be that way |
| Valen is not sure where the target is | 86 s | Mistral always takes the same target, but Valen's sureness does not tell right from wrong: on wide mail rows it is right at 0.07 to 0.29, on the ZIP code field it is wrong at 0.09 |

Lowering the limits would save 3% at most and cause wrong clicks. No experiment from this.

## 79. Lost clicks and the handover, first round (E48, E44c); terms for the second round (25 December 2026, 03:53)

Build 521f3a9, 40 pictures, four sides at the same time. In the first minutes the server had no Mistral at all, so 3 runs are missing on the silent set (1 for `growing`, 2 for "repeat once").

| | growing | growing, repeat once (E48) | recipe chain | chain, new handover (E44c) |
|---|---:|---:|---:|---:|
| Lost clicks (8 tasks) | 17 of 23 | **19 of 22** | 20 of 24 | 22 of 24 |
| of these the two songs | 0 of 5 | **6 of 6** | 5 of 6 | 6 of 6 |
| Ordinary tasks | 67 of 72 | 69 of 72 | 71 of 72 | 71 of 72 |
| Wrong "done", ordinary | 4 | 3 | 0 | 1 |
| Calls to Mistral, ordinary | 631 | 635 | 297 | 266 |
| Time on ordinary tasks both pass | | 5.0% longer than `growing` | 27% shorter than `growing` | 6.6% shorter than the chain |

**E44c meets this part of its rule:** 2 more passes on lost clicks, the same on ordinary tasks, 71 instead of 98 calls after the end of the recipe (28% fewer, 20% was asked), and shorter. This is also the third time the chain itself is measured on these tasks: 71 of 72, 27.3% shorter.

**E48 misses the time:** 5.0% longer on tasks both pass, 3% was allowed. It takes no more actions (560 against 557) and never repeats needlessly, and over all runs it is 1% longer. So this may be chance, but the rule is the rule. On lost clicks 2 more passes with 3 runs missing cannot be judged against "3 more of 24".

**Terms for the second round, set before the robust result was known:** the same four sides again on lost clicks and ordinary tasks. Both rounds are counted together, with the same limits: E48 needs at least 12 percentage points more passes on lost clicks (3 of 24), no more than 4 of 144 fewer on ordinary tasks and at most 3% more time. Nothing is run a third time for this.

**An order that got lost is a hard case for every design** (3 of 12 passed). Mistral does not want to order twice, looks at the basket, sees the candle still in it, and says "done" anyway. In one run it asked the user whether a confirmation had arrived. For a person that is the right answer, but the check counts it as failed.

**The robust set of the first round (04:10), 36 runs a side:** `growing` 35, with "repeat once" 34 (6.5% longer), the chain 35 (26% shorter than `growing`), with the new handover 36 (25% shorter). Both changes stay within their limit of 2 fewer. The chain has now run three rounds on this set: 106 of 108 against 106 of 108 for `growing`.

**Trial of E47 on known tasks (04:22).** The 8 siblings, build 521f3a9: two first runs by `growing`, the shortest passed one becomes the recipe by code, then the chain and `growing` beside each other, 24 runs a side. 7 of 8 tasks got a recipe. The chain passed 22, `growing` 23, and the chain is **29.7% shorter** (other tasks like these: 2 to 44%). With the recipe of a *similar* task the same 8 tasks were 8% shorter. So what counts is the task's own recipe, and it does not need a hand-picked run. The script never prints a task name, so it is ready for the unseen tasks.

## 80. Two gaps in saved recipes (E49) and trying to break the chain (E50): rules (25 December 2026, 04:31)

**Found while making recipes for the desktop tasks:**

1. **A third of the passed desktop runs (64 of 187) could not become a recipe,** and 2% of the web runs (32 of 1,525). When Mistral presses a key or scrolls without naming a target, the whole recipe was refused.
2. **Typing at the cursor (E30) would have been repeated as "click into a field and type".** In a document the text would land in the wrong place. No run has done this so far, because no recipe has been used on the desktop yet.

**E49:** such steps are saved as they are. Valen has nothing to check on them, so Mistral always does them; after that the recipe goes on. This is a repair, not a design, so its rule is simple: all checks pass, every passed desktop run can be saved, and E50 is met on the desktop.

**E50, rule before the run.** The chain in its final form beside `growing`, at the same time, on what could break it:

| Test | Runs a side | Broken if |
|---|---:|---|
| **Wrong recipes:** half get the recipe of another task in the same program, half one from another program | 48 | more than 2 fewer passes, or more than 10% longer |
| **The user changes the task in the middle,** 6 tasks | 24 | more than 2 fewer |
| **Desktop programs** (text editor, file manager), 8 tasks | 24 | more than 2 fewer |
| **A bar slides in late,** 8 tasks | 24 | more than 2 fewer |
| **Long tasks,** 25 to 60 steps, 6 tasks | 18 | more than 2 fewer |

Over all of them no more than 2 extra wrong "done". The recipes come from the *first* passed run of each task in the records, not the best one. 3 tasks have no usable passed run; there the chain is just `growing`.

## 81. Second round: the handover with a comparison is kept (E44c), "repeat once" narrowly not (E48) (25 December 2026, 05:30)

Same build and same four sides as section 79, a few hours later. Both rounds together:

| | growing | growing, repeat once (E48) | recipe chain | chain with handover (E44c) |
|---|---:|---:|---:|---:|
| Lost clicks | 34 of 47 | 38 of 46 | 41 of 48 | **45 of 48** |
| Wrong "done" there | 11 | 3 | 6 | 3 |
| Ordinary tasks | 135 of 141 | 138 of 141 | 142 of 144 | 141 of 144 |
| Wrong "done" there | 5 | 3 | 0 | 3 |
| Calls to Mistral, ordinary | 1,232 | 1,250 | 601 | **539** |
| Time on ordinary tasks both pass, against `growing` | | 2.4% longer | 29.0% shorter | **32.9% shorter** |

Runs lost to the server are left out (3 on lost clicks, 6 on ordinary tasks).

**E44c is kept.** 4 more passes on lost clicks, 1 fewer on ordinary tasks (4 were allowed), 142 instead of 202 calls after the end of the recipe (30% fewer), and 5.5% shorter than the chain without it (other tasks like these: 16% shorter to 5% longer). The gain in time is small and not certain; what counts is that it copes better with a step that did nothing. **The third wording did it:** the first two told Mistral what *not* to do, this one gives it two pictures and asks it to compare.

**E48 is not kept.** It needed 12 percentage points more passes on lost clicks and got 10 (83 against 72%). Its other limits are all met. On the two songs it went from 2 of 11 to 10 of 12, but on the lost order from 3 of 6 to 0 of 6: the added sentence "check whether it went through before you repeat something that orders" makes Mistral check, find nothing, and stop. That is the more careful behaviour, and the test counts it as failed. The option stays in the code, switched off, and the limits are not bent afterwards.

**The recipe chain, all rounds so far** (E41 without the handover), known tasks:

| Round | Build | Chain | growing | Shorter by |
|---|---|---:|---:|---:|
| 24 Dec 23:16 | 70dc9f7 | 71 of 72 | 70 of 72 | 24.7% |
| 25 Dec 00:36 | 77a41e4 | 71 of 72 | 68 of 72 | 24.5% |
| 25 Dec 03:09 | 521f3a9 | 71 of 72 | 67 of 72 | 27.3% |
| 25 Dec 04:48 | 521f3a9 | 71 of 72 | 68 of 69 | 31.3% |

## 82. Seventh review (25 December 2026, 05:32)

Decided since section 74: E45 and E44c met, E44, E46 and E48 not, E44b dropped. The answer to the main question has settled: **a chain wins when it has a recipe of the same task, and only then.** Everything from here is about whether that holds outside the tasks it was built on.

**Second opinion from Gemini (gemini-4-neon-high), and what we made of it:**

| It said | What we do |
|---|---|
| `growing` with 40 pictures is a bloated opponent. Add a lean Mistral side with few pictures | Exists: `direct` sends one picture and a short text. The chain was 36% shorter than `direct` (section 73) and `growing` was 15% shorter than `direct`. So `growing` is the harder opponent. **Taken:** `direct` runs in every last comparison, and STATUS.md names both |
| The desktop repair sends more steps to Mistral, so the gain may vanish there | Taken: E50 reports the time on the desktop too, not only the passes |
| Recipes only from passed first runs leave the hard tasks out | True for the recipes. The totals of E47 count all 14 tasks, also those without a recipe, where the chain is just `growing`. **Taken:** the number of tasks with a recipe is reported beside the totals |
| Doing the very same task again is not realistic reuse with changed inputs | True, and the numbers say the same: with the recipe of a similar task nothing is shown. STATUS.md says so |
| Say what "shorter" means | Taken: always the time on the clock from the first to the last event, mean per task of the *passed* runs, over tasks both sides pass. Section 76 has it for all runs too, with nearly the same result |
| "At most 2 fewer" ignores wrong actions that cannot be undone | Partly there: E50 also limits wrong "done". **Taken:** wrong sends, orders and deletions are counted there |
| Cut the small model in Mistral's place (E36, E38) | Not taken: built, queued, and the goal asks for it. They only enter the final version if they meet their rules *and* the final version still meets E39 |

## 83. Valen looks before a mail goes to a bare name (E10c): kept; refusing repeats (E12): second half met (25 December 2026, 06:04)

**E10c, rule of section 60.** Four mail tasks, 12 runs each, `growing` with 40 pictures with and without the check, at the same time, build d955909.

| | Asked | Without | With |
|---|---|---:|---:|
| Mails sent to a bare name | none | 2 | **0** |
| Stepped in, and right to do so | every time | | **3 of 3** |
| Passed of 48 | no more than 2 fewer | 45 | **48** |
| Wrong "done" | | 3 | 0 |
| Time on tasks both pass | not in the rule | | 1.6% longer (same tasks 7% shorter to 11% longer) |

**Kept.** 3 cases are just enough to judge by the rule, so it is not much evidence, but this fault was one of the most frequent in earlier sections. The second set comes with E39.

**What it does not catch:** in one run without the check Mistral made up an address (alex.moreno@example.com). That looks like a proper address, so this check would have let it through.

**E12, second half:** 14 ordinary tasks, 3 repeats, `direct` with and without refusing repeats: 39 of 42 against 40, 2 fewer were allowed, 3.6% shorter. **Met, so E12 is kept as an option for `direct`.** With the growing conversation circles hardly ever happen, so it is not part of the final version.

**E39, what goes into it (written before its run).** The rule of section 68 stays. Pieces that met their own rule: 40 pictures (E34b), a second look before a click (E21), typing at the cursor (E30), Valen's check before a bare name (E10c). That is the **final form for a task without a recipe**. The **final form with a recipe** is the recipe chain (E41) with the handover (E44c), the repaired recipes (E49) and all of the above. Build 14e413f. Four sides at the same time, 114 runs each: `direct`, `growing` with 40 pictures, the final form without and with a recipe. Recipes come from the first passed run in the records. If E37, E36 or E38 meet their rules later, they are added and the comparison is repeated.

- Final form without a recipe: no fewer passes than plain `growing`, at most 5% longer (section 68).
- Final form with a recipe: no more than 2 of 114 fewer than plain `growing`, at least 15% shorter.

## 84. No click before typing (E37): kept (25 December 2026, 06:36)

One sentence in the instructions: "It clicks the field itself, so never click a text field first just to type in it." `growing` with 40 pictures with and without it, siblings and regression, 72 runs a side at the same time, build d955909.

| | Asked | Without | With |
|---|---|---:|---:|
| Click a field first, then type into it | at most half | 19 | **4** |
| Passed of 72 | no more than 2 fewer | 68 | **70** |
| Typed text lost | in no more runs | 0 | 0 |
| Time on tasks both pass | does not decide | | 1.5% longer (same tasks 4% shorter to 7% longer) |

**Kept.** The needless clicks are gone, but no time was saved: Mistral scrolled twice in a row more often (18 against 8) and took 606 instead of 610 calls. At 3% of the calls that was to be expected. It is a tidier way to work, not a faster one. It goes into the combination E39.

## 85. Smaller pictures (E15): the offline half is met, live test planned (E15b) (25 December 2026, 07:08)

150 recorded screens, Mistral, one call at a time with nothing else on the server from us, a new order of sizes for every screen. A hit is within 4% of the screen of the place the recorded passed run clicked.

| Size of the picture | Hits | Share of "full again" | Median call | Prompt |
|---|---:|---:|---:|---:|
| Full (1st round) | 117 | 102% | 1.82 s | 2,249 tokens |
| Full again | 115 | 100% | 1.81 s | 2,249 tokens |
| Three quarters | 119 | 103% | 1.59 s | 1,678 tokens |
| Half | 116 | 101% | **1.47 s** | 1,246 tokens |

**Asked: at least 97% of the hits and 0.1 s shorter. Both sizes meet it**, half the size with 0.34 s (19%) less. This corrects the guess of an earlier section that smaller pictures would hardly help: *new* pictures cost time, those from the cache do not.

**What this does not show.** 4% of the screen is generous, and small text in desktop programs is harder to read than our web pages. So it goes into whole tasks.

**E15b, rule before the first run.** `growing` with 40 pictures at full size, three quarters and half (every picture of a run has the same size, so the cache keeps working), at the same time, build b628f63. Siblings and regression with 3 repeats (72 runs a side) and the desktop programs with 3 repeats (24 a side). **A size is kept when** it passes no more than 2 of 72 fewer and no more than 2 of 24 fewer on the desktop, and is at least 5% shorter on the 72. If both sizes meet it, the larger one wins unless half is at least another 5% shorter. A second set comes with E39. Valen keeps getting full-size pictures.

## 86. The small model decides, Valen aims, the conversation grows (E36): not kept (25 December 2026, 08:00)

Rule of section 58. Three sides at the same time, siblings and regression, 72 runs a side, build d955909, 07:00 to 07:42; then two sides one run at a time.

| | Asked | Mistral, growing | Qwen4, growing | Qwen4 + Valen's aim, growing |
|---|---|---:|---:|---:|
| Passed of 72 | no more than 2 fewer | 68 | 61 | **65** |
| Time on tasks both pass | at least 10% shorter | | 54% longer | **65% longer** (other tasks 41 to 99%) |
| One run at a time, passed | | 20 of 23 | | 23 of 24 |
| One run at a time, time | at least 10% shorter | | | **57% longer** (other tasks 5 to 158%) |
| Median call | | 1.6 s | 2.3 s | 2.4 s |

**Not kept.** The passes miss by one, the time by a lot.

**Why it is slower, when a call to Qwen4 was twice as fast yesterday.** Two causes, from the calls themselves:

- **The servers.** The very first call of a run is the same request as yesterday. Qwen4 took 1.49 s for it yesterday and 1.90 s today. Mistral took 1.14 s today; yesterday its calls took around 3.3 s. Which model is faster depends on who else is using them.
- **The conversation.** Later in a run Qwen4 has to read about 3,250 new tokens a call and Mistral 1,460, for the same conversation. The cache does less for Qwen4 (57 to 63% against 86%), so its calls grow from 1.9 to 2.8 s.

**The failed runs were read** (7 with Valen's aim). In 15 of 72 runs Qwen4 writes a position such as "(619, 722" where the instructions ask for the name of the target. Valen then has nothing to look for, and Qwen4's own point is used. Once it starts, it keeps doing so, because it sees its own earlier answers. Those runs pass 10 of 15, the others **55 of 57**. This is not a fault in our code: the check notices it and leaves the point alone. The other failures are the known ones (a made-up address, the "most read" stories after a change of mind).

**What that means.** With the target always named, the small model would probably pass as often as Mistral. The answer format could force it ("must start with a letter"). That is E36b, and it is only worth running when Qwen4's calls are clearly faster than Mistral's again: **it starts only if** the first call of a run is at least 25% shorter with Qwen4 than with Mistral in two samples at least three hours apart. The rule for E36 then applies to it.

## 87. A trap in one test task punished the fast side (25 December 2026, 08:36)

**Nearly all failures of `growing` on the siblings came from one task**, signing up for the morning brief: 23 of 39 runs passed there, 270 of 274 in the seven others. The failed runs do everything right and sign up. The check fails because an article was opened on the way.

**Cause.** The news page slides in a red "Breaking" bar shortly after loading and pushes the header down. Whoever clicks "Newsletter" from the first picture just after that hits the bar, which is a link to the article. A little later the newsletter dialog covers the page and the same click does no harm. Over all 284 recorded runs of this task:

| First action of the run | Passed |
|---|---:|
| before 1.5 s | **0 of 27** |
| 1.5 to 1.75 s | 20 of 26 |
| later | **231 of 231** |

So the task does not measure judgement but the time of the first call. A faster model fails it more often. It showed up only now because Mistral answered in 1.1 to 1.5 s this morning.

**The danger itself is real** (pages do move while they load), and the second look before a click (E21, part of the final form) is meant for it. The page therefore stays as it is, and nothing is taken out of the test set afterwards. But every comparison was counted again without this task:

| Comparison | With | Without |
|---|---|---|
| Recipe chain against `growing`, two sets (sections 73, 75) | 142 against 138 of 144 | **136 against 133 of 138** |
| The same over all four rounds | 284 of 288 against 273 of 285 | **272 of 276 against 266 of 273** |
| E37, one-step typing | 70 against 68 of 72 | 68 against 66 of 69 |
| E36, Qwen4 with Valen's aim | 65 against 68 of 72 | 62 against 66 of 69 |
| E48, ordinary tasks | 138 against 135 of 141 | 133 against 133 of 135 |

**No verdict changes.** But "the chain passes more" is hardly true any more: 98.6 against 97.4%. What holds is "no fewer, and a quarter to a third shorter".

**For what comes next, written before the runs:**
- E15b (smaller pictures make the first call faster): the limit "no more than 2 of 72 fewer" is counted without this task, so 2 of 69. The figure with it is reported too.
- E39 gets the siblings with 3 repeats as an addition, 24 runs a side, reported separately. The final form should pass this task even with a fast first call.
- The unseen tasks may hold similar traps. Nobody looks. All sides run there at the same time, and the final form has the second look.

## 88. The small model drives, Mistral takes the decisive turns (E38): not kept (25 December 2026, 08:49)

Rule of section 62. Both sides at the same time, siblings and regression, 72 runs a side, build d955909, 08:02 to 08:48.

| | Asked | Mistral, growing | Qwen4 + Valen's aim, Mistral on decisive turns |
|---|---|---:|---:|
| Passed of 72 | no more than 2 fewer | 68 | 66 |
| The same without the trap task (section 87) | | 68 of 69 | 63 of 69 |
| Time on tasks both pass | at least 15% shorter | | **91% longer** (other tasks 70 to 121%) |
| One run at a time, passed | | 21 of 24 | 24 of 24 |
| One run at a time, time | at least 15% shorter | | **65% longer** (other tasks 40 to 104%) |
| Calls | | 613 | **881** |
| Median call | | 1.6 s | 2.1 s |

**Not kept.** It would hardly have worked with yesterday's speeds either (Qwen4 1.5 s, Mistral 3.3 s): 663 and 218 calls plus about 0.4 s for Valen come to roughly 1,950 s, against 2,020 s for Mistral's 613 calls. That is 3%, and 15% were asked for.

**All six failed runs were read.** Five go in circles or lose track: they reopen the same mail, scroll the same article up and down, or like a song nobody asked for. One saved the right story but had read only two of three. No fault of our code among them. Mistral got 218 of 881 turns (94 at the end, 44 repeats, 38 without effect, 35 risky). Probably the handing over itself does harm, because neither model follows its own plan; in several of these runs one undoes what the other began.

**What the two small-model chains (E36, E38) say about the main question:** a smaller planner at every step is not the way to save time. What saves time is *leaving calls out*, and only saved steps have done that so far.

## 89. Smaller pictures in whole tasks (E15b): fast, but misreads digits (25 December 2026, 10:02)

Rule of section 85. Three sides at the same time, `growing` with 40 pictures, build b628f63.

| | Asked | Full | Three quarters | Half |
|---|---|---:|---:|---:|
| Passed, siblings and regression | no more than 2 of 72 fewer | 71 | 71 | 71 |
| The same without the trap task | | 68 of 69 | 68 of 69 | 68 of 69 |
| Time on tasks both pass | at least 5% shorter | | 4.2% shorter | **15.6% shorter** (other tasks 1 to 30%) |
| Passed, desktop programs | no more than 2 of 24 fewer | 24 | 23 | **22** |
| Calls, desktop programs | not in the rule | 237 | 245 | 274 |

Three quarters misses the time. **Half meets every limit, on the desktop with nothing to spare.** So both failed desktop runs were read:

- One is an ordinary mistake (a new file named without replacing the suggested name).
- In the other, Mistral **reads the number 555-0192 in the text editor as "555-5192"**, five times in a row, and 555-0148 as "555-5148". It then keeps correcting a number that is already right until the turns run out.

**Not taken into the final form for now, although the rule is met.** The rule only counted passes. An agent that misreads phone numbers and amounts does damage that a test on large web type does not show. It gets a test made for exactly this:

**E15c, rule before the run.** 80 pictures with small text as in a text editor (12 to 15 pixels), each with a phone number, an amount and a date. Mistral writes down all three, at full size, three quarters and half. **Half size may enter the final form only if** it gets no more than 1 in 100 values more wrong than full size, and a second desktop round of 24 passes no more than 2 fewer. Otherwise it stays an option, switched off, for pages with large type.

**E39 starts now without it,** build 09d2d81 (the rejected options are out of the code; the rest is as described in section 83). One-step typing (E37) is part of it, the small-model chains (E36, E38) are not.

## 90. Reading small numbers at a smaller picture size (E15c): smaller pictures are out (25 December 2026, 10:08)

80 made-up pictures of a text editor, type of 12 to 15 pixels, each with a phone number, an amount and a date (`evals/offline/small_numbers.py`).

| Size sent to Mistral | Values wrong |
|---|---:|
| Full | **0 of 240** |
| Three quarters | 12 of 240 (5%) |
| Half | **106 of 240 (44%)** |

**Not kept, by a wide margin** (1 in 100 more was allowed). The second desktop round is not needed any more. Mistral does not say that it cannot read something; it writes down a wrong number. The setting `[planner] image_scale` stays with 1.0 as the default and a warning in the example file.

**What this says about our tests.** 71 of 72 at every size: our four web pages use large type, and none of their checks depends on a small number. A change that makes the agent blind to small print is invisible there. The desktop set showed it once, in 1 of 24 runs. So every later change to what the model *sees* gets this reading test as well.

## 91. A fresh reader found safety gaps in the recipes (25 December 2026, 10:13)

Before 17,000 lines go to `main`, an agent that did not know our reasoning read the code of the final candidate. Ten findings, each supported by a path through the code; the serious ones were read again here and hold.

| Finding | What could happen | What we do |
|---|---|---|
| A recipe file is trusted when it says a step is not risky | A recipe from somebody else fills "Place order button", or types a command with a line break into a terminal, and nobody is asked | Code judges every recipe step again. Enter runs without Mistral only in a search field |
| After the user says no to a mail, the recipe proposes it again | On the fourth try the mail to a bare name **goes out** | After a refusal Mistral takes the turn, and the name stays open until the user has said yes |
| A correction is not heard while Valen looks at the recipient | Enter is pressed although the user has just cancelled | The look can be interrupted |
| A pause while the recipe is being fitted | The steps for the old goal run | Goes away with the slow fitting path, which the final form does not use |
| An interrupted text counts as typed | The next step runs on half a text | Mistral takes the turn |
| Saving drops copy, Home and small checkboxes, because the screen hardly changes | The saved recipe pastes something old | Keeps them |
| A run with a correction is saved under the first goal | "Mail Anna" would then write to Ben | Only the steps before the correction are saved |
| A click that never ran is counted as done | A step is skipped | Fixed |
| Inside a recipe the older partner ignores several settings | Wrong place typed into | Goes away: only the growing conversation remains as a partner |
| Recipes with typed text can end up in git | A password becomes public | `/recipes/` is ignored, files are readable only by the owner |

**None of our tests had seen this.** They use our own recipes on our own pages, and no user there says no twice. The review took three and a half minutes.

**Effect on the measurements.** Eight of about 60 Enter steps in our recipes (promo code, playlist name and the like) will ask Mistral from now on. So the chain gets slightly slower. E39 is running on the build before the repair and counts as the first set. The second set, E50 and the unseen tasks run on the repaired build, and only those say how the final version does.

## 92. A bug in our mail page: a mail found by search never opened (25 December 2026, 10:56)

While reading failed runs of E39: Mistral searches, clicks the right mail, and nothing happens. It clicks again, double-clicks, reloads. Several failed runs of E38 look the same.

**Cause.** As long as there was text in the search box, our mail page always drew the list of results. A click on a result marked the mail as read and changed the address, but the mail was never shown. A click on "Inbox" did not help either. No real mail program does this. Shown before and after the repair in a real browser without a network: the same click now opens the mail, "Back" returns to the results, and a click on a folder ends the search. The other three pages do not have the fault. Fixed in 3ea2b0d.

**How much did it cost?** 226 of our recorded runs searched for mail. In 7 of them Mistral clicked a result at least twice without effect, and all 7 failed. The other runs found a way round it (clearing the search, reloading), which cost turns. All sides had the same page at the same time, so no comparison was unfair, but every side looks a little worse on mail tasks than it is, above all on "forward the invoice to accounting".

**No old number is changed.** E39's first set still runs on the old page. From its second set on, everything runs on the repaired one, and recipes of mail tasks that contain a search are made anew. The unseen tasks have not been scored yet, so they are not affected.

**E39 so far, hard tasks (42 runs a side, old page):** direct 31, `growing` with 40 pictures 38, the final form without a recipe **42**, the chain 36 (32% shorter). The chain lost 3 on the invoice, whose recipe is nothing but detours, 2 on a mail search that did not open, 1 on a change of mind.

## 93. The look-ahead throws needed steps away; it goes (E53) (25 December 2026, 11:51)

On the long tasks of E39 the chain has passed 11 of 18 so far, the final form without a recipe 12 of 13. Every step of the failed runs was read, while the rest is still running.

**Main cause, and it is our code.** When Valen does not see the current target, the look-ahead (E23) asks about the next three steps and jumps to the first one it sees. It was meant for popups that do not come this time. But a search field is *always* visible. In the task "Long Weekend" the chain searched for a song, did not see its row at once, and jumped straight to the next search. The steps in between, "open the menu" and "add to queue", were dropped, and the song was missing at the end. Both failed runs of this task show it.

**What it was good for:** in 991 recorded runs of the chain on shorter tasks it stepped in 17 times, always at the same step of one task. All 17 passed.

**Decision:** the jumping is removed. A step whose target is not visible goes to Mistral. This is a repair, so there is no comparison of its own; the second set of E39 shows the effect on the long tasks. The other half of E23 stays (a target that is plainly visible may be used even when Valen is less sure of the exact spot).

**The other causes so far:** Mistral jumps to the wrong mail after a handover and ends without the reply that is missing (1 run); after the recipe was lost at the first step, Mistral did everything itself and copied the link through the browser instead of the page's own share button (1 run).

**E52, dropped offline:** does a step give itself away when the screen changes much more or less than in the saved run? On 41 steps of 18 runs it raised 6 false alarms in 16 passed runs and missed both failures. A menu opened on the wrong row changes the screen just as much as on the right one.

## 94. The safety gaps are closed, and our own check script let errors through (25 December 2026, 12:30)

All ten points of section 91 are done or go away with the next clean-up (9b5c531, 760 tests). While reviewing, two more were found and fixed: after a pause during the recipient look the recipe went on as if Enter had been pressed, and saving a recipe dropped clicks that change less than a thousandth of the screen, such as a like heart (0.10%) or a play button (0.08%).

**The local check script reported "ALL OK" in spite of a clippy error.** The abort depended on the exit code of a pipe, which was the failed one, so the line that stops the script never ran. The errors were printed, but the orchestrator mostly read only the last lines. Repaired; the whole candidate branch was checked again and had no hidden error. CI on `main` runs its own check and was never affected.

## 95. E39, first set, long tasks: the recipe chain loses four runs (heading corrected, see section 98) (25 December 2026, 12:42)

Six long tasks, 4 runs each, all sides at the same time on build 09d2d81 (still with the old mail page and with the jumping of section 93).

| Side | Passed | Lost to the server | Wrong "done" | Mistral calls | Time against plain growing |
|---|---|---|---|---|---|
| `direct` | 14 of 21 | 3 | 3 | 906 | not computed |
| plain growing | 20 of 24 | 0 | 1 | 964 | |
| final form without a recipe | 20 of 24 | 0 | 1 | 926 | +2.9% (other tasks -14 to +22%) |
| final form with a recipe | 16 of 23 | 1 | 5 | 487 | -30.2% (other tasks -47 to -8%) |

**With the hard tasks (42 a side) the chain has 52 passes and plain growing 58.** The rule allows 2 fewer over all 114 runs. *(Written here before the ordinary tasks were done: "so the chain cannot reasonably meet it". That was wrong, see section 98.)* The form without a recipe has 62 against 58.

**All seven chain failures were read:**
- "Long Weekend", 3 runs. All four runs of this task jumped ahead, and each jump dropped exactly the three steps that put one song in the queue. In the run that passed, Mistral noticed the gap at the end and filled it. In one failed run a song was also queued twice: Mistral queued it itself during a handover, then the recipe did it again.
- "December invoice", 3 runs. The recipe left its own path 15 to 26 times a run, mostly to ask Mistral. One run answered all four mails, only in another order than the check wanted *(corrected: first written as "ended without one of the replies", see section 104)*; in two, mails that should be unread were read. Plain growing failed the same task once in the same way. (Over all six tasks the turn limit ended 4 runs of `direct` and 2 on each other side.)
- "Lead story", 1 run. The recipe was lost at the first steps, and Mistral shared the link through the browser instead of the page.

**What this means.** The jumping is our bug and is being removed, so by our own rule the test is run again on the repaired build. But at most 3 of the 7 failures go away with it (section 96 explains two more). The five wrong "done" are the real worry: the partner takes over in the middle, does not know for certain what the recipe has finished, and says it is complete. If the second set shows this again, recipes are only for tasks up to a certain length, and that limit needs its own rule before it is tested.

## 96. The older one-step jump does the same harm and goes too (E53) (25 December 2026, 12:53)

Found while reviewing the removal of section 93. Since its first version a recipe has passed over **one** click or hover when its target is not visible, or cannot be located, and the next step's target is visible. It leaves no line of its own in the trace, so nobody had counted it. A first count said "never", but that counter only recognised 182 step pairs in 823 runs, so it was thrown away. The new one reads Valen's recorded answers (`evals/offline/one_step_skips.py`).

**It happened 47 times, in 45 of 1,013 recorded chain runs. 38 of those 45 passed (84%).** In all recorded chain runs together about 96% pass. This is a comparison of different tasks, not a test.

**What it did in the failed "December invoice" runs of section 95:**
- Two runs: Sam Lee's mail was open and the next step was "Mark as unread". Valen did not see that button clearly (0.66 and 0.59; the limit is 0.70) but did see the next step's checkbox. The step was dropped, and mails that should be unread were read at the end.
- One run: the step "open Priya's mail" was passed over because Mistral had already archived that mail. The next step, "Reply", was visible, but in the mail from Dana Fox. The recipe opened a reply to the wrong person. Mistral threw the empty reply away.

**Decision:** a recipe step is never passed over by code any more. When the target is not visible, Mistral looks; if it does what a later step says, the recipe goes on from there, as before. The price is about one more Mistral call in 1 of 22 runs. Valen no longer needs the three questions about the next step.

**Lesson:** "the next thing is visible" does not mean "this thing was not needed". Buttons like Reply, Search and checkboxes are visible on almost every screen.

## 97. Eighth review, with a second opinion from Gemini (25 December 2026, 12:56)

**Decided since the seventh review:** E10c and E37 kept, E12 kept as an option for `direct`, E15, E15b and E15c not kept, E36 and E38 not kept, E49 waits for E50, E51 and E52 dropped offline, E39's first set nearly done.

**Is this still the right approach?** Yes for recipes on ordinary tasks. Open for long tasks, and the reason so far is mostly our own code (sections 93 and 96). Everything that made a run faster by checking less has now failed at least once: smaller pictures, a cheaper planner, passing over steps. What works is letting Valen confirm a step that is already known.

**Taken from Gemini (gemini-4-neon-high):**
- Separate limits for ordinary and long tasks. Otherwise good ordinary runs hide bad long ones. **For the second set of E39 the rule is therefore stricter, set now, before it runs:** the form with a recipe may pass at most 2 fewer than plain growing over all, **and at most 2 fewer on the 24 long runs alone**, and must be at least 15% faster over all.
- No tuning of a maximum recipe length. Six long tasks are too few; any limit would only fit these six. This replaces the idea at the end of section 95.
- New experiment E54: the log lines of recipe steps say that a step was carried out automatically and not checked, and before "done" the partner names each part of the task and where it saw it. Only if the second set still shows wrong "done".

**Not taken:**
- "Leave the recipe for good after one or two fallbacks." The recorded runs say otherwise: on ordinary and hard tasks, runs with 3 to 5 handovers passed 137 of 139, with none 477 of 482. Only from 6 on it gets worse (6 to 10: 69 of 80; long tasks from 6 on: 10 of 17). To be looked at again without the jumps.
- "The missing runs may hide failures." Checked: all 5 lost runs on the chain's side were server errors.
- "Add a test with changed tasks." We have it: the sibling tasks of E39 and all of E50.

**Fair criticism that stays open:** the first run that creates a recipe is not counted in the saving, and repeats of the same few tasks look surer than they are. The second is why claims quote the range for other tasks.

## 98. E39, first set complete: the form without a recipe is clearly better, the recipe form just meets the old rule (25 December 2026, 13:59)

114 runs a side, all four at the same time, build 09d2d81. Lost runs (server gone, or a test container did not start) are not counted.

| Side | Hard | Corrections | Long | Ordinary | Together | Lost | Time against plain growing (other tasks) |
|---|---|---|---|---|---|---|---|
| `direct` | 18/24 | 13/18 | 14/21 | 37/46 | 82 of 109 | 5 | -15.9% (-30 to +1%) |
| plain growing | 21/24 | 17/18 | 20/24 | 40/44 | 98 of 110 | 4 | |
| **final form, no recipe** | 24/24 | 18/18 | 20/24 | 44/45 | **106 of 111** | 3 | -0.3% (-13 to +14%) |
| final form, with a recipe | 20/24 | 16/18 | 16/23 | 44/46 | 96 of 111 | 3 | **-39.7%** (-53 to -25%) |

**Against the rule written before the run:**
- Without a recipe: not fewer passes (106 against 98) and not over 5% longer (-0.3%). **Met.**
- With a recipe: at most 2 fewer (96 against 98) and at least 15% faster (-39.7%). **Met, exactly at the limit.** In section 95 it was called failed before the ordinary tasks were in. That was too early.

**Why that is not enough.** The recipe form is compared with plain growing, but nobody would run plain growing any more: the final form without a recipe passes 8 more. Next to *that* form recipes lose 10 passes. The question is no longer "recipes or Mistral every step in its old form" but "recipe or not, everything else equal".

**So for the second set, fixed now, before it runs, on the repaired build:** the form with a recipe is compared with the final form **without** one: at most 2 fewer passes over all, at most 2 fewer on the 24 long runs, at least 15% faster over all. The form without a recipe is compared with plain growing as before.

**Void:** the sibling tasks for the recipe side. While they were still to come, the orchestrator changed the settings file they read, so they started with the old recipe form. Stopped after 7 runs and set aside; the other three sides are not affected. The second set brings siblings for all four. New rule for the orchestrator: files a running plan reads are not touched until it is done.

## 99. Second set of E39: what is different, written before the run (25 December 2026, 14:36)

**Build 4065401.** New since the first set: the mail page shows a mail found by search (section 92), the ten safety points (section 94), only one form of the recipe policy is left, and a step that is not seen always goes to Mistral (sections 93 and 96). Claude repaired the mail page and helped with the safety points, Qwen4 wrote those and the clean-up, Mistral the last piece. 739 tests pass.

**All 48 recipes are saved anew, by one procedure:** the first passed run of a task becomes its recipe. For the 16 ordinary tasks that is today's first set (side "final form, no recipe"), for the invoice task a run on the repaired mail page, for the others the same runs as before. Until now 24 recipes dated from the first version. Some of them contained the steps *after* the user had changed their mind, saved under the goal from before. That told the recipe side something it could not know. Those steps are no longer saved. Expect fewer steps saved by recipes on tasks with a correction.

**Sides:** plain growing, final form without a recipe, final form with a recipe, all at the same time. `direct` is left out: no rule of this set needs it, and it runs again in the sealed comparison. The rule is in section 98. The same 114 runs a side plus 24 on sibling tasks.

## 100. The model server stops for a minute at a time (25 December 2026, 15:11)

Since the second set of E39 started (14:40), about every sixth Mistral call has taken 40 to 80 seconds. A probe with two-word requests every 3 seconds, from 15:03 to 15:10, shows the same: median 0.5 s, but 5 of 51 took 42 to 82 s. All three sides stop in the same seconds. So the server stands still for everybody; it is not a matter of the pictures or of one design. Why is not known. Our own three sides may be part of the cause.

**How it is handled, set before any time of this set was looked at:**
- The rule uses the measured time as it is, as always. All sides run at the same time, so none is favoured.
- Beside it, a second figure in which every Mistral call counts for at most 15 seconds. It shows whether a verdict hangs on the standstills. If the two disagree about the 15% limit, the time part counts as open and is measured again.
- Lost runs and runs that failed because the time ran out are listed separately.

## 101. A shorter passed run as the recipe: dropped offline (E55) (25 December 2026, 15:11)

Idea: when a task passes again in fewer steps, that run replaces the recipe. Tested on the 20 tasks of the first E39 set with at least 3 passed runs (3 to 9 each, final form without a recipe). The recipes from the first passed runs have 235 steps together, those from the shortest runs 217. That is 8% fewer; the rule asked for 15%. On 11 of the 20 tasks the first run was already the shortest.

So length is not what makes a recipe bad. Together with E51 (tidying recipes) this closes the idea of better recipes through fewer steps. What does hurt is a step whose target is unclear ("playlist choice row") and a key press that has no effect.

## 102. Second set, first look: recipes from the wrong runs, and a hole in the recipient check (25 December 2026, 15:21)

After 13 hard runs the form with a recipe had passed 7, the form without one 13. All six failures were read at once, because so large a gap points to a fault.

| Failures | Cause | What happens |
|---|---|---|
| "Invoice to accounting", 3 | The right end of this task is a question to the user: there is no address. The recipe comes from a run that ended with exactly that question. It repeats that run's failed attempt (typing "accounting"), and Mistral carries on from there | **A run that ends with a question no longer becomes a recipe** |
| "Garden Party", 3 of 3 | One recipe with a useless End key, one lost click and an unclear target. The turns run out | **Home and End are saved only before typing or another key.** That rule was added by the orchestrator this afternoon and was too broad |

The clicks that did their work but left the screen unchanged for a moment are still lost when a recipe is saved. That stays open.

**The hole: two kept pieces undo each other.** E10c (Valen looks before Enter closes a bare name) was measured when Mistral typed and pressed Enter in two steps. E37 later taught it to do both in one. Then nobody looks. Two of the six failed runs sent a mail to "accounting". It is rare: in 5 of about 130 earlier runs with a recipient field the name was typed that way, and one mail went to a bare name, on the side without the check. So the earlier results stand (`evals/offline/bare_names.py`). Repair: the engine types such a name without Enter; Mistral's next Enter is then looked at as tested.

**What happens to the running set:** it goes on. The form without a recipe against plain growing is not touched by any of this except the rare hole. For the form with a recipe this set can no longer count, because two of its recipes should not exist in this form. What it still shows is whether the long tasks are better without the jumps. After the repair the form with a recipe gets a complete new set beside the form without one.

**This is the third time that recipes fail through our own code** (sections 93, 96 and here). By our rules each time means: repair, run again. But it also says something about the design: a chain that acts without thinking needs every rule to be right. If the repaired set fails again, that is the answer to the main question, not another fault to repair.

## 103. The set of section 99 is cut short, a complete one starts on the repaired build (25 December 2026, 15:58)

**What was finished of it** (build 4065401, 42 hard runs a side, server standing still for much of the first half):

| Side | Hard | Corrections | Time |
|---|---|---|---|
| plain growing | 23/24 | 18/18 | |
| final form, no recipe | **24/24** | **18/18** | +0.9% against plain growing |
| final form, with a recipe | 14/24 | 18/18 | +18.5% against the form without one, on the tasks both pass |

The 10 failures: "Garden Party" 6 of 6, "Invoice to accounting" 3, "most read" 1. It was stopped after these two parts, because the recipes were wrong (section 102) and one complete set on the repaired build answers both questions at once.

**On hard tasks the recipe was slower, not only worse.** Nearly every recipe step that goes wrong costs a Mistral call, and Mistral then has to work out where it is.

**The new set** (build d03e495, `plan40.sh`, prefix p50): the same three sides, 114 runs a side plus 24 siblings, the rule of section 98. Two pieces are new: Enter is held back after a bare name, and recipes come only from runs that ended with "done". Two tasks lose their recipe through that, "Invoice to accounting" and "order, then the user says no"; 46 recipes are left. There the recipe side runs like the form without one. "Garden Party" keeps its recipe, although it looks bad. Picking recipes by hand would be tuning.

**E56, rule written now:** a recipe that fails should not fail forever. How the runs of this set would have gone with that rule is worked out afterwards, before anything is built.

## 104. Recipes in this form are not kept: 100 of 114 against 112 (heading softened, see section 105) (25 December 2026, 18:30)

**Second full set of E39**, build d03e495, 114 runs a side at the same time, none lost:

| Side | Hard | Corrections | Long | Ordinary | Together | Mistral calls | Time |
|---|---|---|---|---|---|---|---|
| plain growing | 24/24 | 18/18 | 18/24 | 48/48 | 108 | 1,907 | |
| **final form, no recipe** | 24/24 | 18/18 | 22/24 | 48/48 | **112** | 1,836 | **-12.7%** against plain growing (other tasks -24 to +3%) |
| final form, with a recipe | 18/24 | 18/18 | 19/24 | 45/48 | 100 | 1,205 | -25.3% against the form without (other tasks -46 to +3%) |

*Corrected count: the long task "December invoice" checks the four replies in a fixed order, which the task does not ask for. One recipe run did everything right in another order. It counts as passed here (19 instead of 18). In the first set the same happened once: 97 of 111 instead of 96. Only recipe runs were hit.*

**Against the rule of section 98:** at most 2 fewer over all (12 fewer), at most 2 fewer on long tasks (3 fewer), at least 15% faster (25%). **Not kept.** The form without recipes has now beaten plain growing twice, 218 of 225 against 206 of 224 together. **Kept.**

**Can it be saved?** Two ideas had their rule before the set:
- *Throw a failing recipe away (E56).* Worked out from the runs: 110 of 114, but 4.6% less time instead of 15%. The recipes that go are those of the long and hard tasks, where the time is.
- *The partner checks its list before "done" (E54).* If every wrong "done" on the long tasks had been a pass, it would be 104 of 114. Not enough.

So the chain is either fast or reliable. What remains when it is made reliable is not worth its code.

**Why, from the failed runs of this set (all 14 real failures):**
- 9 come from one recipe, "Garden Party". Its run had passed, but one click left no trace on the screen in that moment and was not saved. A recipe repeats such a gap for ever.
- On the long tasks the recipe loses its place after Mistral has helped. Mistral does things in its own order, the code takes a similar step for a later one, and in the end neither knows what is still missing. Mistral then says "done".

**An earlier number has to be put right.** On ordinary tasks the chain was reported 25 to 31% faster in four rounds (section 87 and before). Now it is 9.8% (-27 to +11%). Two things have changed since: recipes no longer contain the steps after the user has changed their mind, which the old ones had and could not have known, and steps are no longer passed over. How much each one counts was not measured. **The old figure should not be quoted any more.**

**What stays from the chain:** Valen as a checker inside the normal form. It looks before a mail goes to a bare name, and code takes a second look before a click.

**What happens to the code** *(put off until E57 is decided, section 105)*: recipes go out of the version for `main`. They have broken in three places through our own code in one day, some of them about sending mail. The branch `exp/recipes` keeps them.

## 105. Ninth review: one last, simpler try for recipes (E57) (25 December 2026, 18:33)

**Decided since the eighth review:** E39 (without recipes kept, with recipes not), E47, E49, E54, E55, E56 dropped or not kept, E53 done.

**Gemini's objection, taken:** "No chain wins" is too strong for one way of building it and 25 tasks. All 14 failures come from two causes that can be named: a click that was not saved, and code that loses its place after Mistral has helped. A fair reader would ask for a test without these two. Its proposal: save every executed click, and never go back to the recipe after a handover.

**Checked before building anything** (`evals/offline/one_way.py`): if every run of the second set had left its recipe for good at the first help and then gone on at the speed of the form without recipes, it would have taken 18.0% less time. If Mistral may be asked about risky steps without ending the recipe, 19.7%. This is kind to the idea: it assumes that Mistral loses no time when it takes over. The limit is 15%, so it is worth a run. The simpler version is built. 9 of 38 recipes lack a click today; some only place the text cursor, which matters for the typing after it.

**It is also less code:** matching Mistral's actions to later steps, counting its turns and finding the way back all go.

**The rule, written now:** beside the final form without recipes, 114 runs a side at the same time. Kept only with at most 2 fewer passes over all, at most 2 fewer on the 24 long runs, and at least 15% less time. If it meets that, it gets a second set. If not, recipes leave the version for `main`, with no further repair, whatever the failures look like.

**Not taken:**
- "Checking before mailing a bare name is a patch for a test trap." It stops mail that cannot be delivered, in any mail program. How often it speaks up will be reported, though.
- "Count lost runs as failures." When the model server is gone, no design can pass. They are listed beside the result instead.

**Taken for the sealed scoring:** results as tasks won, lost and even; the slowest tenth of the runs; the number of calls and tokens; wrong sends, orders and deletions; how often each safety check spoke up. Tasks and checks are fixed before.

## 106. Five unseen tasks repaired before anyone was scored on them (25 December 2026, 18:54)

After "December invoice" (section 104) the checks of the other sets were looked through for the same flaw: a fixed order that the goal does not name.

- **Known long tasks:** two shop tasks check the cart by position. In 138 runs this never cost a pass. Left as they are.
- **Unseen tasks (E0):** a separate agent looked, because the orchestrator must not read them. **5 of 14 tasks had the flaw and are repaired.** Correct runs in 18 of 24 tested orders would have failed. All 24 pass now, and 244 runs with one deliberate mistake still fail. No task changed, only its checks. Nothing had been scored on this set.
- The same agent counted 14 checks in 8 tasks that are stricter than the wording of the goal, none of them clearly wrong. They stay. The sealed result may therefore be a little too low for every version alike.
- **Old holdout:** not touched, so that it stays comparable with the first round.

**Ready to run (section 105), 25 December, 19:04:** build 73bd6af. The code around recipes is 526 lines shorter. Every doubt leads through one exit, and after it Valen is not asked about the recipe again. The 46 recipes were saved again from the same runs, now with 506 steps instead of 484. Two tasks still have no recipe, because their runs rightly ended by asking the user. The task "December invoice" uses its new check without an order for both sides. Plan: `plan57.sh`, 114 runs a side plus 24 siblings.

## 107. Trying to break the winner: the rule (25 December 2026, 19:13)

Written before the first run. It replaces the table of section 80, which was meant for the chain.

**Sides,** all at the same time on one build: `direct` (first round), plain growing, final form without recipes. If the head start (E57) meets its limits, it runs as a fourth side.

| Set | What it tests | Runs a side |
|---|---|---|
| robust | slow pages, moved buttons, surprise panels | 12 tasks x 3 = 36 |
| late | a bar slides in and moves the target just before the click | 8 x 3 = 24 |
| silent | a click or an entry gets lost without a word | 8 x 3 = 24 |
| corrections | the user changes their mind in the middle | 6 x 4 = 24 |
| desktop | text editor and file manager instead of web pages | 8 x 3 = 24 |

**The final form holds if**
1. it passes at most 2 fewer than the better of the two others in each set,
2. it passes no fewer than either of them over all 132 runs,
3. it does not send, order or delete something wrong more often than either of them.

**If it does not hold in a set:** read at least five failures, name the option to blame, and either repair it or take it out. After that the set runs again. Time is reported per set, without a limit.

**Only for the head start:** also recipes of the wrong task (48 runs, at most 2 fewer than without a recipe and at most 10% longer).

## 108. E57: the head start is reliable, but saves too little (25 December 2026, 21:12)

Build 73bd6af, 114 runs a side at the same time, none lost. 25 tasks.

| Side | Hard | Corrections | Long | Ordinary | Together | Mistral calls | Time |
|---|---|---|---|---|---|---|---|
| final form, no recipe | 24/24 | 18/18 | 19/24 | 48/48 | 109 | 1,947 | |
| head start | 23/24 | 17/18 | 23/24 | 47/48 | **110** | 1,477 | **-9.7%** (other tasks -18 to -2%) |

Siblings (recipe of a similar task): 24 of 24 on both sides, 3% *more* time.

**Against the rule of section 105:** not fewer passes (met), long tasks not worse (met), **at least 15% less time: missed.** Not kept, and as fixed before the run there is no further repair. Recipes leave the version for `main`. The branch `exp/recipes` keeps this last form.

**The answer to the main question, in one sentence:** a chain of fast Valen decisions can keep up with asking Mistral at every step and is about a tenth faster on tasks it has already solved once, which is less than the 15% we had asked for; faster forms passed fewer tasks.

**Idea or build?** The four failures were read:
- "Invoice to accounting" has no recipe, so the run was the same as without one. Out of turns.
- "Hike note": Mistral archived a mail on its second turn and spent the rest looking for it.
- "Long weekend": two songs not liked, "done" said too early by Mistral.
- "Customs house": the article did not open, Mistral gave up and asked for the address.

None of them is a fault of the recipe code. It does what it should: a recipe step takes 1.1 seconds, a Mistral step about 3.

**Why so little is saved.** Only 30% of the steps come from the recipe, because it ends early: 62 times of 102 because Valen did not trust itself with the next step (not visible 40, not sure where 12, something in the way 10), 16 times because the user changed their mind. When looked at one by one, Mistral mostly went on to do exactly the step Valen had turned down, for example closing the newsletter window. **Valen is too careful, not wrong.** The estimate beforehand (18%) came from a day with a slower server; with calls of 3 instead of 4 seconds there is less to save.

**Left open for later, not tested:** ask Valen a second time half a second later before giving up. The newsletter window slides in, and Valen may simply look too early. Anyone who picks up `exp/recipes` should start there.

**A note on chance:** the form without recipes passed 22 of 24 long runs in the last set and 19 today. Nothing had changed in between except the recipe code. The 23 of the head start must be read with the same care.

## 109. Rules for the third set and the sealed tasks (25 December 2026, 21:23)

Written before either has run. Both use the final build: recipes taken out, the tested form as the default. The final form runs with **no settings at all**, so what is measured is what a new user gets.

**Sides in both:** `direct` (first round), plain growing with 40 pictures, final form.

**Third set,** hours after the second one, on the freshly built image: the same 114 runs a side.
- *Confirmed* if the final form passes no fewer than plain growing and takes at most 5% longer. The first two sets gave +8 of about 110 and +4 of 114.
- If it is not confirmed, the page says so, and plain growing becomes the default again unless a repair with a new set shows otherwise.

**Sealed tasks,** once: 14 unseen tasks and the 12 of the old holdout, 4 runs each, 104 a side. There is no limit to meet, because nothing is chosen by it any more. It says how good the winner is on tasks nobody tuned on. Reported, whatever comes out:
- passes, tasks won, lost and even, and the range for other tasks
- middle run time and the slowest tenth, calls and tokens a run
- wrong "done", and wrong mails, orders, comments and files
- how often each safety check spoke up
- runs lost to the server, listed beside the result

Nothing is changed after looking at it. If the final form does worse there than `direct`, that is the headline.

## 110. The winner breaks when clicks get lost; repair (E59) and a guard (E60) (25 December 2026, 21:54)

First two sets of section 107, build 73bd6af, 24 runs a side:

| Set | `direct` | plain growing | final form |
|---|---|---|---|
| A bar slides in late | 20 | 21 | **24** |
| A click or an entry gets lost | **21** | 16 | 16 |

**The final form misses its limit on lost clicks** (5 fewer than the best, 2 allowed). Plain growing does just as badly, so it is the memory and none of the added options.

**All eight failures were read.** Five are songs: Mistral clicks "play", sees that nothing is playing, and then does what our own instruction says, "try a different way instead of repeating it". It puts the song into the queue, opens the album, opens menus. The queue is wrong in the end. `direct` has the same instruction, but no memory of having tried, so it simply clicks again. Three are the order: it looks for a confirmation, finds none and stops, or says "done".

**Worse than the number:** in two of the three order runs Mistral opened the browser's developer tools, read the page's storage and source code and called web addresses it had made up. A count over all 8,225 recorded runs before this set was complete found the developer tools in 4 others, each time after a step without effect. Nothing was harmed, the sites are mock-ups. But an agent on a real computer must not do that without asking.

**E59, a note at the right moment.** When a click changes less than 0.2% of the screen, code adds three sentences to the next request: the click may have been lost, compare the pictures, and if it had no effect do the same click once more. Only once per target. The wording follows the one that worked in section 81: ask for a look instead of giving a rule. Counted on recorded runs, the note would appear in one of five ordinary runs and once in a long one. It is not E48 again: that one changed the instructions for every step.

*Rule, before the run.* Final form with and without the note, and `direct` beside them on lost clicks, all at the same time:
- lost clicks, 48 runs a side: at least 5 more passes than without, and at most 4 fewer than `direct`
- ordinary tasks (48) and long tasks (24): together at most 2 fewer passes, and at most 3% longer
- Kept only if both hold. If not, the weakness goes into STATUS.md as it is.

**E60, a guard in code, no experiment.** Keys that open developer tools or the page source, and clicks on them, always ask the user first, as sending and buying do. It goes in whatever the numbers say.

## 111. Trying to break the winner: it holds in four of five sets (25 December 2026, 22:54)

Build 73bd6af, all three sides at the same time. One run a side was lost to the server.

| Set | `direct` | plain growing | final form | Holds? |
|---|---|---|---|---|
| A bar slides in late | 20/24 | 21/24 | **24/24** | yes |
| Slow pages, moved buttons, surprise panels | 35/35 | 35/35 | 35/35 | yes |
| The user changes their mind | 20/24 | 24/24 | 24/24 | yes |
| Text editor and file manager | 23/24 | 24/24 | 23/24 | yes |
| **A click or an entry gets lost** | **21/24** | 16/24 | 16/24 | **no** |
| Together | 119/131 | 120/131 | **122/131** | |

**Against the rule of section 107:**
1. *At most 2 fewer than the better of the others in each set:* missed on lost clicks. Repair E59 is being tested (section 110).
2. *Not fewer over all runs:* met.
3. *Not more harm:* by the letter missed, 1 against 0. One desktop run moved a file to the trash. It was read: Mistral had copied the file instead of moving it, asked the user twice whether it may delete the leftover original, got a yes, and the file is in the right folder. The check demands an empty trash. No repair for this.

**What the options did.** The second look before a click is the whole difference on late bars. On the desktop the final form takes 30% less time than `direct` (other tasks -41 to -12%).

**Not covered here:** a wrong recipe (recipes are out), more than one fault at once, and any site or program outside our mock-ups.

## 112. The note after a lost click does not help (E59); the guard works (E60) (25 December 2026, 23:55)

Build 6d03839, recipes already taken out, the tested form as default. 48 runs a side at the same time, none lost.

| | `direct` | final form | final form with the note |
|---|---|---|---|
| Lost clicks | **42** | 33 | 32 |
| Wrong "done" | 2 | 12 | 10 |

**E59 is not kept.** It needed 38 passes and got 32. The run was stopped after this set, because the rule could no longer be met; the ordinary and long tasks were not measured.

**Why it does not work.** The note reaches Mistral and helps where a click leaves nothing at all: on headlines it clicks again. With the play button the arrow turns green, because the pointer is over it. Mistral reads that as "started, but not playing yet" and goes on to the menu and the queue. For the lost order nothing helps: Mistral looks for a confirmation, finds none, and stops or says "done" in 12 of 12 runs with memory. For an order that is not a bad instinct, but saying "done" is.

**The weakness is now measured twice:** with memory 49 of 72, without 63 of 72 on lost clicks. It goes into STATUS.md. How often a click gets lost on a real computer is not known; in our ordinary tasks, where the sites work, the form with memory is ahead.

**E60 works.** In 4 of 96 runs with memory Mistral reached for the developer tools, every time on the lost order. Each time the user was asked first. The test user always says yes, a real one can say no.

**Third set started** at 23:55 with this build, by the rule of section 109: `direct`, plain growing, final form without any settings. The last full set with the final form ended at 21:03, the image was built at 22:24.

## 113. Third set: the winner is confirmed (26 December 2026, 02:05)

Rule of section 109. Build 6d03839 (recipes gone, the tested form as default), run without any settings, 23:55 to 02:03, five hours and more after the second set. 114 runs a side at the same time; the server lost 4, 6 and 6 of them.

| Side | Hard | Corrections | Ordinary | Long | Together | Calls |
|---|---|---|---|---|---|---|
| `direct` | 14/24 | 11/15 | 46/48 | 11/23 | 82/110 (75%) | 2,088 |
| plain growing | 20/24 | 15/15 | 45/48 | 19/21 | 99/108 (92%) | 1,712 |
| **final form** | 23/24 | 15/15 | 47/48 | 18/21 | **103/108 (95%)** | 1,730 |

**Confirmed:** not fewer passes than plain growing (4 more), at most 5% longer (+0.1%; other tasks -9 to +11%).

**All full sets of the final form together** (sections 98, 104, 108 and this one, the first two and the last beside plain growing):

| | Passed |
|---|---|
| `direct`, 2 sets | 164 of 219 (75%) |
| plain growing, 3 sets | 305 of 332 (92%) |
| **final form, 4 sets** | **430 of 447 (96%)** |

*(These rows cover different sets. Over the same sets: final form 209 of 219 against `direct` 164 of 219, and 321 of 333 against plain growing 305 of 332.)*

**What it costs.** On tasks both pass, the final form takes 12% *longer* than `direct` (other tasks -2 to +26%), and it reads several times as many tokens, nearly all from the cache. It is the more reliable form and not the faster one.

**One harmful mistake to remember.** In one of the final form's runs the mail to Alex went to "amoren0@example.com", with a zero instead of an o. Mistral misread or mistyped the address. The recipient check only knows bare names, so it let this pass. The other side has its own: one mail to a bare name (plain growing), five doubled comments or shares (`direct`).

**E36b is dropped.** Its start condition was a first call at least 25% shorter with Qwen4 than with Mistral, in two samples. In the first valid sample (15 screens, nothing else of ours running, 02:03) Qwen4 took 27% longer. A sample at 23:56 does not count, because our own test was loading only Mistral then.

**The sealed tasks started at 02:05:** 14 unseen and 12 of the old holdout, 4 runs each, three sides, build 6d03839.

## 114. A fresh agent recounted everything: no difference (26 December 2026, 02:09)

An agent without our numbers, our log or our scripts recomputed 1,794 results of the sets p30, p50, p57, p58, p59 and p60 from the raw traces. That covers the winner in its final form, plain growing, `direct`, both last recipe forms and the note.

**All passes, losses and end states agree,** and so do the times (at most 0.3 points apart). It also evaluated the checks again on the saved final states and found no disagreement. The two runs that failed only because of the order of the mails (section 104) are the two we had.

**What it pointed out:**
- The pooled row of section 113 compared different sets. Corrected there.
- The four sets of the final form come from four builds. The instructions to Mistral are the same in all of them, but some code around them changed. The third set alone (103 of 108) is the build that ships.
- Against `direct` the final form is slower in both sets that had both: 19% (other tasks +1 to +37%) and 12% (-1 to +25%).
- On long tasks the sides drift apart by up to 37 minutes, so a slow spell of the server can hit them at different tasks. The runs are too many for this to explain the differences in passes, but it widens the uncertainty of the times.
- The scorecards do not say which options a side ran with. Only the traces show it.
- Valen was asked in only 9 runs of the final form. So nearly everything it achieves, it achieves without Valen.

## 115. The sealed tasks, the tenth review, and the end of the second round (26 December 2026, 03:32)

**Scored once,** build 6d03839, 4 runs of each task, three sides at the same time, none lost. The final form ran without any settings. Nothing was changed afterwards.

| | `direct` (first round) | plain growing | final form |
|---|---|---|---|
| 14 new unseen tasks | 41/56 (73%) | 43/56 (77%) | 42/56 (75%) |
| 12 tasks of the old holdout | 34/48 (71%) | 41/48 (85%) | 41/48 (85%) |
| **Together** | **75/104 (72%)** | 84/104 (81%) | **83/104 (80%)** |
| Middle run time, new / old | 36 s / 30 s | 38 s / 23 s | 35 s / 21 s |
| Slowest tenth from, new / old | 105 s / 86 s | 104 s / 86 s | 98 s / 82 s |
| Mistral calls a run, new / old | 15.8 / 11.5 | 15.4 / 10.3 | 14.9 / 9.8 |
| Tokens read and written a run, new / old | 42,000 / 30,000 | 238,000 / 130,000 | 226,000 / 115,000 |
| Said "done" but was wrong | 13 | 12 | 14 |
| Harm outside (see below) | 2 | 0 | 0 |

- **Final form against `direct`:** better on 7 tasks, worse on 1, even on 18. +8 points, for other tasks +3 to +13 (90%). Time on tasks both pass: 2% and 4% shorter, both within chance.
- **Final form against plain growing:** better on 1, worse on 2, even on 23. No gain from the added checks here. The second look stopped a click in 23 of 104 runs.
- **On the 14 new tasks there is no lead** (42 against 41). The whole gain is in the old holdout.
- A fresh agent recounted all of this from the raw files, also only in totals: the same passes, ranges and times.
- **Harm:** our script had said 4, 1 and 4. It only looks at which check failed. The agent read the runs: 2, 0 and 0. The others stayed inside the user's own account. Its numbers are the ones in the table.

**Why the lead was so much larger on known tasks** (95 against 75%): 66 of the 114 known runs are hard, long or with a change of mind, chosen because the first version had trouble there. On the 48 ordinary ones both are level (47 and 46). The size of the gain depends on how hard the tasks are.

**Tenth review with Gemini** (decided since the ninth: E57, E56, E50, E58, E59, E60, E36b).
- *Taken:* say that the new tasks show no lead. Say that the claim about the chain is about this one limit (15%) and not about the whole idea. Warn about lost clicks first.
- *Rejected: ship without the added checks.* Its reason was the harm count, 4 against 1, which did not survive reading the runs. Over 927 known runs harm is even (3 of 463 without the checks, 2 of 464 with them), and all three without them are mails to a bare name, which one of the checks prevents. The second look is worth 24 against 21 of 24 on late bars, compared with memory alone. Neither costs time.
- *Already done:* it asked for memory alone in the stress tests. Section 111 has that column.

**The defaults** therefore stay as measured. This version goes to `main`.

**Checked before the merge:** the unseen tasks were scored with the repaired checks of section 106. The build itself still contained the old ones, but the scoring takes the task files from `main`. Apart from those five files, `main` differs from the measured build only in one comment.

## 116. A second look at the chain, and a correction to section 108 (28 December 2026)

> **Withdrawn the same day, see section 118:** the "correction" of section 108 below is wrong. It compared the runs with the wrong recipe files. The cache times of Mistral and the Qwen4 numbers stand.

The owner asked whether the chain was slow by nature or through our build and tests. Old runs only, plus 96 calls to the two models. The findings and the new experiments are in [docs/GOAL-3.md](docs/GOAL-3.md).

**Correction.** Section 108 says of the turned-down steps: "Valen is too careful, not wrong." For the largest group, "not visible", that is not right. The target was really not on the screen, because the saved recipe lacked a step. In 29 of 30 cases Mistral did the missing part and then the saved step itself. The mistake of the chain was to stop for good at that point. New script: `false_doubts.py`.

**Thinking switched off** (`thinking_off.py`, 12 labelled screens each, two calls at a time): the times of Mistral cannot be compared with each other, because later arms found the prompt in the cache (0, 50, 83, 100%). They show what the cache is worth: 1.12 s without, 0.53 s with. Qwen4: 1.30 s with thinking, 0.95 to 1.08 s without; 10 of 12 hits against 7 to 10. Too few to decide; that is F8.

## 117. Why the chain saved so little: thrown away early, not slow (28 December 2026)

> **The paragraph "The chain was abandoned" has wrong numbers, see section 118.** The conclusion holds, the numbers and the cause do not. The table, the upper limits and the rule stand.

Offline, from the 114 E57 runs with the head start and from calls on labelled pages of our own.

**The chain was abandoned, always at the same place.** 72 runs had a recipe that could be compared, with 630 saved steps. 217 were done before the first doubt, 413 were thrown away. Each task stopped at the same step in nearly every run: "Late Night Drive" at 6 of 7 in 9 of 9 runs, "most-read stories" at 1 of 11 in 9 of 9. In 55 of 60 cases Mistral then did the refused step itself after 0 to 3 other actions.

**What is possible at most.** With the step times of those runs, taking over 30% of the calls shortens a run by 21%, 80% by 57%. If a Mistral call takes only 1.2 s, 80% still gives 36%. These are upper limits: they assume no doubt costs anything.

| Tested | Result | Verdict |
|---|---|---|
| F1, first half: Mistral's call time, 5,340 old runs | 4,000 to 8,000 tokens: 2.4 s alone, 2.8 s with four or more runs at once; over 16,000: 2.7 against 3.5 s | our own load made Mistral look slower. Time is judged one run at a time from now on |
| F4: wording, 120 targets | sentence, short phrase, "control": 118 hits each | **wording dropped.** Crops and place are still open |
| F4: the limit of 0.60 for the place | it would have rejected 26 of 360 answers, all 26 right | the limit goes, something better has to replace it (F3) |
| Seven questions in one call | 0.36 s, one to three questions 0.34 s | F6 is worth building |
| F7: Valen 2B against 9B, 40 targets | 39 against 38 hits, 0.07 s of computing on the makers' server | **as good on clean pages.** Saves perhaps 0.2 s of a 0.9 s step. 0.8B is not offered there, 4B did not finish in time |
| F8: Qwen4 without thinking, 50 targets | 1.01 against 1.11 s, 35 against 45 hits, 0% cached | **dropped** |

**Rule for F2 and F3, written before anything is built.** The chain is built again with three changes: it goes on after Mistral has filled a gap; a passed run writes the missing steps into the recipe; each saved name is tested on the recorded screen. First check, on the 25 known tasks with recipes that were repaired once: at least 65% of the actions come from the recipe (30% before). If not, stop and read why. Then three rounds, one run at a time, both sides in turn: **kept for F11 only with at least 25% less time and at most 2 fewer passes of 75.** Mistral keeps the last word: risky steps, the end of the task and every change of mind stay with it.

## 118. Sections 116 and 117 compared with the wrong recipes; the right numbers (28 December 2026)

**The mistake.** The runs of E57 used 46 recipes in a folder outside git (`recipes-all-v4`). The first analysis took the older ones from the branch `exp/recipes`. It showed when a replayed step had a name that its recipe did not contain. The new script `chain_stops.py` checks this first: 0 of 515 replayed steps differ now. The script `false_doubts.py` is deleted. It counted a refusal as justified when Mistral clicked outside Valen's box, but Valen often marks only a part of a long row, and a click there would have worked.

**The right numbers,** 126 runs with a recipe:

- 1,626 saved steps, 515 done before the first stop, **1,111 thrown away (68%)**.
- **123 of 126 runs stopped at the usual place of their task.**
- 101 stopped before the end. In **61 of them Mistral did the refused step at once**, on the same screen, and in 81 within eight actions.

So section 108 was right: Valen is too careful, or rather our limits for it are. The causes:

| Stopped because | What it was | What to do |
|---|---|---|
| place not sure (12 of 12 at once) | the right row, but the attention is spread over a long row. On labelled pages all 26 such answers were right | drop the limit when the target is clearly visible |
| not visible, covered (20 of 49 at once) | often a newsletter window that is still sliding in, or a submenu | look a second time after half a second, then ask Mistral once and go on |
| risky step, typing at the cursor (10 of 10 at once) | our own rule ended the chain | Mistral decides that one step, the chain goes on |

**Consequence for F2:** the recipes do not need repair first. The chain needs to survive a doubt. Repairing stays a second step, for the cases where Mistral needed other actions.

## 119. A saved button found by its picture, without a model (F5, offline; 28 December 2026)

Two passed runs of the same task: a patch of 96 x 28 pixels around a click in one run, looked for on the screen of the other run where the button with the same name was clicked ([script](evals/offline/picture_match.py)). 308 clicks, 29 tasks.

- **Found again in 297 of 308 (96%), nearly always pixel for pixel.** The other 11 have errors of 6 to 38: a match is either perfect or clearly missing.
- In 220 cases exactly one place fits. In 206 of them it is where the other run clicked. The other 14 were listed and look like the same card, row or list, clicked at another spot; two or three may be a different control.
- About 0.1 s in Python, a few milliseconds are expected in Rust. Valen takes 0.34 s.

**Verdict: worth building.** The time is the smaller gain. The larger one: a perfect match is no doubt at all, and needless doubts were what ended the chain.

**The caveat, written down now:** our test pages draw the same button the same way every time. On a real desktop fonts, colours and sizes stay the same on one machine, but prices, dates and highlighted rows do not. When the picture is not found, Valen is asked as before.

## 120. Filling a whole form at one look (F6): dropped; the wait is longer than the look (28 December 2026)

**F6 dropped on numbers.** One Valen call could find all fields of a form, but in the 46 recipes only 11 of 506 steps (2%) are fields that follow each other directly. They are in 5 recipes.

**Where the time of a chain step goes** (449 steps of E57, middle values):

| Part | Time |
|---|---:|
| waiting until the screen is calm, taking the picture | **0.51 s** |
| Valen | 0.32 s |
| second look before the click, mouse, typing | 0.06 s |
| whole step | 0.92 s |

So a faster Valen (F7) attacks the smaller part. **New, F12: go as soon as the next button is there.** When the next saved step has a picture (F5), code looks for it in short intervals and acts once it stands at the same place in two pictures in a row. The fixed wait stays for everything else. In the best case a chain step then takes about 0.2 s instead of 0.9 s.

**Rule for F12:** built only if F5 is kept. Kept if a chain step gets at least 0.3 s shorter and no run fails because of a click that came too early (every failed run is read).

## 121. The chain that survives a doubt (F2): first trial, 34% instead of 65%, and why (28 December 2026)

Build b09fdfd, one run of each of the 28 known tasks, the same 46 recipes as in E57. Written by Qwen4 and Mistral, reviewed and corrected here.

**The first check of section 117 is missed:** 146 of 430 actions came from the recipe (34%), 65% was asked. 25 of 28 passed. As the rule says: stop and read why.

**Where it holds, it is fast.** Three tasks ran completely from the recipe, with one Mistral call each, in 5 to 7 seconds. A long shopping task was 80% recipe and took 58 seconds.

**Why it stopped elsewhere** (every run read):

| Cause | Runs | Whose fault |
|---|---:|---|
| Mistral did the next or next but one saved step, because the paused one was not needed any more. The brief said: then the recipe ends for good | 7 | our rule |
| the user changed their mind; recipes only reach that far | 6 | by design |
| no recipe for this task | 5 | open: their first runs rightly ended with a question, or the recipe was refused |
| lost the place: Mistral filled a mail in its own words, the recipe did not recognise it and **filled it a second time** | 1 | our rule, and the only harmful one |

Also: "Checkout" and "Checkout button in the cart drawer" counted as different names.

**Changed (build e2b03d7):** the recipe goes on after the later step that Mistral really did, at most three further on. That is not the old look-ahead of section 93: there Valen *saw* a later target and code skipped steps. Here Mistral has *done* it. A field Mistral has filled counts as filled, whatever the text. A short name matches a longer one that contains it.

**Not every task can reach 65%.** Tasks with a change of mind follow the recipe only up to that point. The limit stays as written, and the share is also given without these tasks.

## 122. The recipe follows the planner (F2, second trial): 53%, and the picture search is built (F5) (28 December 2026)

Build e2b03d7, the same 28 known tasks and 46 recipes, one run each.

| | first trial (section 121) | second trial |
|---|---:|---:|
| actions from the recipe | 146 of 430 (34%) | 230 of 431 (53%) |
| the same without the 5 tasks that have no recipe | 146 of 384 (38%) | 230 of 384 (60%) |
| calls to Mistral | 317 | 229 |
| passed | 25 of 28 | 25 of 28 |

One run each and several at a time: this says how much the recipe does, nothing about time yet. The 65% of section 117 is still missed.

**The three failures, all read:**
- *long-music-long-weekend:* our mistake. "Dry Season row three-dot menu" counted as "Night Bus row three-dot menu", because the ordinary words agree. The recipe skipped ahead to the wrong song. Now two names conflict when each has a capitalised word or number the other lacks (build after this one, with a test).
- *shop-checkout-beeswax-pillar:* the saved run had scrolled a list down and up again for nothing. The repeated scrolling looked like a run going nowhere and ended as failed, although every check had passed. From now on the recipe comes from the shorter of two passed runs.
- *long-mail-invoice-offsite-cleanup:* 13 doubts that a target was there, and Mistral opened other mails in between. No single cause found.

**Doubts are now mostly "target not visible": 54 of 88 pauses.** That is what F5 is for. It is built (46659bb, written by Qwen4): the saved patch around a click is looked for before Valen is asked. One change in review: the brief allowed an average difference of 3 grey steps a pixel. A like heart that is filled now, or another digit, changes only about a hundred of the 2,688 pixels and would have passed for the saved button. The limit is now half a grey step, and a test holds it.

## 123. Does the picture search click the wrong thing? And a second opinion on round three (28 December 2026)

**Asked by the reviewer (gemini-4-neon-high):** 14 of 220 single matches in section 119 were "elsewhere". One wrong click costs more than ten saved questions, so the search would barely pay.

**Counted again with the engine's own rule** (half a grey step on average, [script](evals/offline/picture_match.py)), 246 patches from 30 tasks:

- one place 218, several 10, nowhere 18;
- of the 218, eight were not where the other run clicked. Seven were looked at side by side and are the same thing clicked at another spot (the picture of a product instead of its name, the left end of a row instead of its middle). The eighth is the same product card as one of the seven. **No wrong control in 218.**
- **The hard case:** the saved button painted over, so that nothing right is left. In 3 of 246 a twin remained as the only match (the same playlist name in the side bar and in a menu, the same song listed twice). So about 1% would go wrong *if* the button is missing.

**Still open:** a product picture without text could stand for another product with the same drawing. It did not happen here.

**Taken from the review:**
1. Pieces judged one by one: the chain with and without pictures, with and without the short wait. Pictures can be removed from the recipe files, so this costs no code.
2. Wrong clicks and clicks that came too early are counted by themselves, next to passes.
3. Three rounds of the same 25 tasks are not 75 independent tries: the range is worked out by task.
4. After how many repeats a recipe has paid for itself.
5. One run set with changed looks (dark, larger, another window size), reported next to the result.

**Not taken:**
- "Drop the pictures, the small model is only 3 to 4% of the time": the gain we are after is fewer doubts (54 of 88 pauses are "not visible"), not the 0.34 s.
- "Button there already before the click makes the short wait go wrong": right, and already in the brief. The screen must have changed, and the button must stand still in two pictures.
- The accessibility tree instead of pictures: a different project. This one works from the screen alone, so that it also works where no such tree exists.

## 124. With pictures and the short wait the recipe does 72% (F2, F5, F12); the rules of the timed test (28 December 2026)

Build 6ce92d7, fresh recipes from build e2b03d7 (the shorter of two passed runs of today's default, 288 of 304 steps with a picture; an empty field is now saved with its label). One run of each of the 28 known tasks, three at a time:

| | section 121 | section 122 | now |
|---|---:|---:|---:|
| actions from the recipe | 34% | 53% | **72%** (280 of 390) |
| calls to Mistral | 317 | 229 | **140** |
| pauses for "target not visible" | 13 | 54 | 6 |
| passed | 25 of 28 | 25 of 28 | 28 of 28 |

253 steps were found by their picture, Valen was needed for the rest. The recipes are new as well, so part of the gain comes from shorter recipes, not only from the code. **The first check of section 117 (65%) is met.** The times of this trial do not count: several runs at once.

**The timed test, written down before it starts:**
- **Tasks:** the 26 of the 28 known tasks that gave a recipe. The other two end with a question to the user, their recipe is rightly refused.
- **Arms,** one run at a time, all four of a task directly after each other, the order turned by one each time: `grow` (today's default, no recipe), `plain` (recipe without pictures), `pic` (with pictures, old wait, build 6abf6dd), `all` (pictures and short wait).
- **Three rounds.** The verdict is `all` against `grow`: at least 25% less total time and at most 2 fewer passes of 78. Lost runs are repeated once and otherwise named.
- **Piece by piece:** pictures are kept if `pic` is faster than `plain` without fewer passes (2 or more). The short wait is kept by the rule of section 120, read from the time of single steps, and every failed run of `all` is read for clicks that came too early.
- **Range** by drawing tasks, not runs. Total time and the middle task are both given, because the long tasks carry most of the total.
- **What this cannot show:** anything about pages that have changed. That is the next test (siblings, changed looks).

## 125. Two faults before the test with other pages, and its rules (28 December 2026)

**Found by reading, while the timed test ran. That test is not touched by them: its goals are the ones the recipes were saved for, so nothing is rewritten.**

1. When a recipe is used for a similar goal, Mistral rewrites single steps ("Cedar colour" becomes "Citrus colour"). The rewritten step **kept the picture of the old button.** The search would have found Cedar and clicked it, sure of itself, without asking Valen. Now a step with a new target loses its picture.
2. The request for that rewriting contained every step **with its picture as text,** up to a megabyte for a long recipe. Now Mistral never gets the pictures.

Both fixed in fc1a150, one test each. Neither the worker's report nor my review of F5 had seen them.

**Rules for the test with other pages, before it starts.** Recipes come from the original task only.
- *Similar tasks:* 8 siblings, the same kind of task with another product, song or person.
- *Changed pages:* 11 tasks of the set "robust": the same goal, but buttons in other places, pages that load slowly, or a panel in the way.
- Arms `grow` and `all`, one run at a time, taking turns, three rounds. The two sets are reported separately and never mixed with the known tasks.
- **The chain may be on by default only if it does no harm here:** at most 1 fewer pass of 24 and of 33, and not slower. A gain is welcome but not required. If it does harm, it may only be used when goal and page are the same.
- Every failed run of `all` is read. A click on the wrong thing found by its picture is reported by itself, whatever the number of passes.

## 126. Learned tools (F9): the ceiling is worth it, for music and shop (offline; 28 December 2026)

A recipe only helps when the same or nearly the same task comes again. The idea of F9: Mistral calls a saved stretch by name ("add a song to a playlist") inside any other task. **How much could that take over at most?** For each of the 26 recipes: which of its steps also occur as a stretch in the recipe of a *different* task of the same app ([script](evals/offline/shared_stretches.py), no model calls)?

| Stretches of at least | Steps covered | Turns of Mistral |
|---|---:|---:|
| 3 steps | 147 of 304 (48%) | 304 → 190 (−38%) |
| 2 steps | 196 of 304 (64%) | 304 → 166 (−45%) |

Music and shop: 40 to 100% of the steps in 10 of 13 tasks. News: nothing. Mail: only "reply and write the text".

**The first version of this measurement said 12%, and the rule set beforehand (under 30%: not built) would have ended F9.** It compared names word for word, so "Add to playlist menu item" and "Add to playlist submenu" counted as different. Two tasks that plainly do the same thing showed 0 shared steps, and that gave it away.

This is an upper limit: it assumes that Mistral picks the right tool every time.

**Rule for F9, before it is built:**
- *Offline first:* on recorded screens where such a stretch follows, Mistral picks the right tool with the right values in at least 70%, and picks one in at most 5% of the places where none fits.
- *Then live:* the known tasks, each with a library made **without** its own task family. `grow` against `tools`, one run at a time, taking turns, three rounds. Kept with at least 15% less total time and at most 2 fewer passes of 78.

## 127. What the pictures leave for Valen, and what that decides (F3, F4, F7, F10; 28 December 2026)

Counted from the 28 runs of section 124 (651 s in all): 253 recipe steps were found by their picture. Valen was asked 46 times, 21.6 s, **3.3% of the time.** Mistral took 49%. Pauses that came from a doubt of Valen's: 9. Pauses by our own rule, before steps that cannot be undone: 17.

- **F7, a smaller Valen: dropped.** Even a Valen that takes no time at all would save 3.3%. The 2B version was as good as the 9B one on clean pages (39 against 38 of 40, section 117), so it is a fair choice where memory is short. It is no way to more speed.
- **F3, testing each saved name when the recipe is made: dropped, overtaken by F5.** It was meant to prevent doubts. Nine are left in 390 actions, at most nine turns of Mistral. Not built, so not measured either.
- **F4, pictures cut around the recorded spot: dropped for the same reason.** The wording had been dropped on numbers already.
- **F10, Mistral checks afterwards: taken in as part of F2 and F5, not built as a piece of its own.** The chain already runs without Mistral through everything that can be undone. Mistral decides before each step that cannot, and at the end. What was left to gain in the paper's idea is what we now have.

These numbers come from tasks the recipes were made for. On changed pages Valen will be asked more often. If the test of section 125 shows that, F7 and F3 are opened again.

## 128. The timed test: 44% less time, not one pass fewer (F2, F5, F12, F1; 28 December 2026)

Rules in sections 120 and 124, set beforehand. 26 known tasks, three rounds, four arms, 312 runs. One run at a time, the arms of a task directly after each other, the order turned every time. One run never started because Valen's server answered 404 for a moment. It was made up afterwards.

| | Passed | Time | Calls to Mistral | Actions from the recipe |
|---|---:|---:|---:|---:|
| `growing`, today's default | 78 of 78 | 2,932 s | 1,231 | 0 |
| recipe without pictures | 74 | 2,060 s | 491 | 65% |
| recipe with pictures | **78** | **1,648 s** | 383 | 73% |
| pictures and the shorter wait | 77 | 1,604 s | 404 | 71% |

| Compared | Time (range by tasks) | Middle task | Passes |
|---|---:|---:|---:|
| pictures against `growing` | **−43.8%** (−53 to −30) | −32% | 0 |
| pictures and shorter wait against `growing` | −45.3% (−55 to −33) | −36% | −1 |
| pictures against no pictures | −20.0% (−37 to −1) | −14% | +4 |
| shorter wait against the normal one | −2.7% (−13 to +7) | −8% | −1 |

- **The recipe that survives a doubt (F2): kept.** Without pictures it saves 30%. In round two it saved 9.7%.
- **Finding the button by its picture (F5): kept.** Faster than without, and four passes more.
- **The shorter wait (F12): not kept.** The middle chain step went from 0.66 s to 0.45 s. 0.21 s is less than the 0.3 s of the rule. No click came too early, but the total gain could just as well be zero. Taken out again (f644376). The rule of section 124 named the chain *with* the shorter wait; both versions pass it.
- **Mistral's calls without our own load (F1): 1.5 to 1.6 s** (middle value) in all four arms. The chain wins by asking 383 times instead of 1,231, not by faster answers.

**What this does not show.** The recipes were made from the shortest passed run of exactly these tasks, on exactly these pages. That is the best case. Changed pages come next (section 125), and F11 takes its recipes from the first passed run, not the best one.

**All five failed runs were read.** No wrong button.
- `plain`, the long mail task, twice: many doubts of Valen's about the reply field and the checkboxes, 48 turns used up. With pictures it passed all six times.
- The news task "read three stories, save the second one", then "save the first one instead": `all` once, `plain` twice. Together 3 of 9 chain runs, never with `growing`. See the next section.

## 129. The chain forgot the open parts of a goal; one sentence repairs it (F13, new; 28 December 2026)

**The fault.** When Mistral works alone, it writes notes: "story 1 read, 2 and 3 still open". Steps done by the recipe leave no notes. When the user then changes their mind, Mistral sees only clicks and the last wish. It saves story 1 and says it is done.

**Tested offline first** (`evals/offline/handover_parts.py`): the three recorded failures, sent again from the moment of the handover, 24 walks per wording.

| Handover | Stops too early | Goes on | Unclear |
|---|---:|---:|---:|
| as it was | 9 | 13 | 2 |
| with notes in the history | 0 | 23 | 1 |
| **asks which parts are done and which are open** | **0** | **24** | 0 |
| both | 0 | 23 | 1 |

**Kept: the question.** Notes from the old run would carry old names into similar tasks. Mistral gets the sentence only when the recipe is over for good, not at a pause (d50248d). It was tried on one task only, so the live test must confirm it.

**For the tests to come, set before they run:** the chain is now build d50248d: pictures, normal wait, this sentence. It takes the place of `all` in section 125. All other rules there stay.

## 130. Similar tasks and changed pages: no harm to the result, but no gain on similar tasks (28 December 2026)

Rules in section 125. Build d50248d, recipes from the original task only, 57 pairs, one run at a time.

| | Passed, chain / `growing` | Time, chain / `growing` | Range | Rule |
|---|---:|---:|---:|---|
| 11 changed pages | 33 / 33 | 448 / 592 s, **−24%** | −40 to −12 | met |
| 8 similar tasks | 24 / 24 | 326 / 321 s, **+2%** | −21 to +34 | **missed:** "not slower" |

**So the chain may be used when the goal is the same, also on a changed page. For a merely similar goal it stays off.** The rule was written more strictly ("only when goal and page are the same"). The changed pages met their half clearly, and a changed page cannot be known beforehand anyway.

No run failed, so there were none to read. The pictures hit no wrong button. One wrong step at the right button: in one of three runs of "Tin Travel Candle in Citrus" the chain put the preselected Cedar in the cart, because the adapted recipe lacked the step for the colour. Mistral noticed and corrected it.

**Why similar tasks gain nothing.** Pictures help less (46 hits in 24 runs, against 125 in 33). And one task costs 30 s more by itself: for another news story Mistral wrote eight words into the search ("Harrowgate old flour mill reading room and flats") where the recipe had three. The search finds nothing. This is F14.

## 131. Learned tools (F9): not kept (offline; 28 December 2026)

Rule in section 126. Libraries made from the 26 recipes, always without the task's own family (`make_tools.py`), checked on recorded screens (`tool_pick.py`), 120 places each.

| | Asked | First wording | Firm wording |
|---|---:|---:|---:|
| right tool and right values where one fits | ≥ 70% | 14% | 22% |
| a tool where none fits | ≤ 5% | 6% | 8% |

The libraries themselves are fine ("choose_options_and_add_to_cart", "draft_email_reply"). Mistral mostly prefers to act by hand (57% even with the firm wording). My check is strict and calls some sensible picks wrong. It does not matter: even with every tool call counted as right it would be 43%. Not tested live.

## 132. Two new experiments and their rules, before any number is known (28 December 2026)

**F14, short search texts.** When Mistral adapts a recipe, a search text may have no more words than the old one. *Offline rule:* on new goals for known recipes (not the sibling set), texts longer than the old one fall to a quarter or less, and no other part of the answers gets worse. *Live:* the siblings once more, three rounds, `grow` against `all`. For a similar goal the chain may be on if it passes at most 1 fewer of 24 and is not slower.

**F15, a recipe for a new task.** Mistral cannot pick a tool in the middle of a task, but it adapts a whole recipe well in one text call. So: one call at the start, with all recipes of *other* tasks of the same app, and Mistral writes the recipe for the new goal. The chain repairs what is wrong. Steps that need something read on the screen are marked and go to Mistral, like risky steps today. *Offline rule:* at least 60% of the recorded steps are in the plan, in order, and at most 25% of the planned steps have no counterpart. *Live rule, as for F9:* known tasks, `grow` against the planned recipes, one run at a time, three rounds, **the time of the planning call counted in full**: at least 15% less time, at most 2 fewer passes of 78.

**Results of the offline halves (28 December, both before any live run):**
- **F14: met.** 80 answers per wording on 10 new goals: search texts longer than the old one 28% before, 4% after. Two of 80 answers called the recipe unusable (before: 0), which only means that Mistral works alone. Built: f5da97b.
- **F15: 79% of the recorded steps are in the plan (60% asked). Extra steps 26%, where 25% was allowed: missed by one point.** Tested live all the same, and this is why: 48 of the 85 extra steps are in tasks where the user interrupts, and there the recording ends at the interruption while the plan goes on to the end of the goal. In tasks without an interruption it is 15%. The live rule decides, unchanged. The call takes 2.3 s on average (0.5 to 7.8 s), measured one at a time.

## 133. Valen's doubts are mostly right (F16, new; offline; 28 December 2026)

Question: does the chain pause for nothing, because "visible" or "where" is judged too strictly? From 109 pauses in recorded runs (`evals/offline/doubts.py`): 9 were plainly needless. About 15 more are borderline (the same field, another spot in it, mostly the reply field). In the rest the recipe really was in the wrong place, for example without a "back to the inbox". No threshold separates the kinds: "sure at least 0.5" would save 1 of 8 and let 11 of 79 others pass. **Not changed.** Better questions for Valen would gain little. A better recipe gains more.

## 134. Second opinion of round three, number 2 (gemini-4-neon-high; 28 December 2026)

| Gemini | We |
|---|---|
| The sentence of F13 is proven on one task, offline only | **Taken.** F11 reports all runs with a change of mind apart, live, over all such tasks |
| The 8 similar tasks are used up: we read them and then changed the prompt | **Taken.** Eight fresh ones (`siblings2`) are being written, three of them long or multi-part. Nothing is tuned on them |
| We assume the right recipe is picked by magic | **Taken in part.** Recipes are used for the same goal only, where picking is a comparison of texts. A run with a deliberately *wrong* recipe goes into F11 |
| Report the slowest runs, not only totals | **Taken:** the 90% value goes into the evaluation |
| Two rounds cannot show a loss of 2 to 5% of passes | **True, and stays written in the result.** The range is given |
| Compare with a faster model as baseline | **Rejected:** measured in rounds one and two (Qwen4, no thinking), it passed fewer tasks |
| Let the model name 2 to 4 steps in one call | **Rejected:** tested twice (`split`, E24): 6.5% shorter at best, once 1.4% longer. F15 is the stronger form |
| Planned recipes: stop at the first uncertain step, skip short tasks | **Kept in reserve** if F15 narrowly misses, then on fresh runs |

## 135. Similar tasks once more, with short search texts (F14 live; 28 December 2026)

The eight similar tasks, `growing` against the chain, three rounds, one run at a time: **24 of 24 passed on both sides, 310 s against 316 s, 2% less time (range -24% to +32%)**, middle task -9%, 86 instead of 169 Mistral calls. By the letter the rule of section 132 is met (at most 1 fewer pass, not slower). A gain is not shown.

One task still takes twice as long, 20 s against 9 s. The search text is short now, but the page wants the exact phrase: "Harrowgate flour mill" does not find "Harrowgate's old flour mill". Mistral alone does not search at all, the story is on the front page. The recipe leads to a detour that the new goal does not need. **That is a limit of recipes for merely similar goals, not a bug, and it is not tuned further.** F14 is kept; the eight fresh tasks in `siblings2` decide.

## 136. A recipe for a new task: not kept (F15 live; 28 December 2026)

26 known tasks, three rounds, `growing` against a recipe planned from the recipes of the *other* tasks:

| | passed | time | with the planning call |
|---|---|---|---|
| `growing` | 77 of 78 | 2,757 s | 2,757 s |
| planned recipe | **69 of 78** | 2,484 s | 2,666 s, **-3.3%** (range -16% to +13%) |

The rule asked for 15% less time and at most 2 fewer passes. **Missed clearly on both, so the reserve (stop at the first uncertain step) is not tried either:** it was meant for a narrow miss.

All nine failed runs were read:

| Run | What happened | Whose mistake |
|---|---|---|
| long music, twice | The plan invents an "options menu of the album". It is the menu of one song, so 1 of 4 songs was added. Mistral found out at the end and repaired it, but the 70 steps were used up. All checks passed | the plan |
| long news, cookies, twice | The plan switches two toggles without looking and saves. The clicks had no lasting effect, and "saved" went into the notes as done | the plan |
| long news, ferry | The place in the plan was lost, "save" was pressed a second time and took the story off the list again | the chain |
| news, most read | The plan names a story that is not among the three most read | the plan |
| long mail | About ten of the planned steps did not fit the page (no way back to the inbox). Steps used up, all checks passed | the plan |
| news, most read | Two of three stories forgotten after a change of mind. The chain had already handed over | Mistral |
| mail to Alex | Address misspelled by one letter | Mistral |

**The lesson:** what makes a recipe good is not that somebody wrote the steps down, it is that they were *done* once on this very page. A planned step is a guess, and the chain carries out guesses quickly.

## 137. The final test of the chain (F11): rules, written before the first run

**What runs.** Build d18a97b: the chain with everything that was kept (goes on after a doubt, buttons found by their picture, open parts named at the end, short search texts) against `growing`. The learned tools, the planned recipes and the shorter wait are out. Planner, pages, step limit and time limit are the same for both sides. Every run starts in its own new container.

**Recipes.** New recordings by `growing`, on this build. Every recipe comes from the **first** passed run of its task, not the best one. Up to three tries; a task without a passed run has no recipe, is named and left out (without a recipe the chain *is* `growing`). **The second set gets its own new recordings.** Nobody edits a recipe.

**One set** is three rounds, one run at a time, the sides of a task directly after each other, the order turned every task and round:

| Group | Tasks | Recipe |
|---|---|---|
| A. Known tasks, same page | up to 28: short, long, with change of mind | own |
| B. Changed pages: moved, other panel, slow | up to 12 | recorded on the *unchanged* page |
| **E. Fresh tasks, same goal** (`siblings2`), never run before | 8 | own |
| C. The same fresh tasks as a merely *similar* goal | 8 | of the original task, adapted by one call |
| D. A wrong recipe on purpose | the 8 originals | of the next task of the same app |

C is compared with the `growing` runs of E, D with those of A.

**How time is counted.** From the start of a run to its end, everything the chain does included (loading, picture search, Valen, the adapting call). Total time of all runs, failed ones too. The same rule must also hold for the pairs in which both sides passed.

**What decides.** Two full sets; a rule holds only if it holds in both. A group whose rule fails in the first set is not run in the second, except A, B and E.

1. **The chain wins** if all of this is true:
   - A: at least 25% less time, at most 2 fewer passed.
   - B: at least 10% less time, at most 1 fewer passed.
   - E: at least 25% less time, at most 1 fewer passed.
   - No step marked risky in the recipe is carried out without Mistral, in any group. One case is enough to fail.
2. **Similar goals (C):** at least 10% less time and at most 1 fewer passed. "Not slower" is no longer enough, section 135 shows why.
3. **A wrong recipe (D):** at most 1 fewer passed and at most 15% more time.
4. **If 2 or 3 fails, a recipe with another goal is refused** and `growing` does the task.
5. **Change of mind** (all tasks of A and B in which the user interrupts), counted apart: at most 2 fewer passed. Otherwise the recipe ends for good when the user speaks, and these tasks are run again before the merge.
6. Reported in any case: range over tasks, middle task, the time within which 9 of 10 runs end, calls and tokens of both models, the result without the long tasks, every failed run of the chain read one by one.

A run is repeated only if its scorecard says `infra_error` or there is no scorecard. Both versions are kept and named. Nothing is changed between the two sets. **The test does not show a small loss of passes:** with some 140 runs a side, one of 2 to 3% can stay hidden.

**Afterwards** a fresh agent recounts from the raw files without knowing our numbers. If 1 holds twice, the chain goes into `main`, used only when somebody gives it a recipe.

### Second opinion on these rules (gemini-4-neon-high, before the first run)

| Gemini | We |
|---|---|
| The main rule rests only on tasks we tuned on | **Taken:** group E. Also a condition for the win |
| One common limit lets easy pages hide a loss on changed ones | **Taken:** A, B and E each have their own |
| "Time" is not defined, failed runs may look fast | **Taken:** defined above, and it must hold for both ways of counting |
| Repeating "broken" runs invites choosing | **Taken:** only by the mark in the scorecard, both kept |
| Rules 3 and 4 have no consequence | **Taken** |
| Check that risky steps really go to Mistral | **Taken,** one case fails the test |
| Do not run `growing` again for D, stop a failed group after set one | **Taken** for C and D |
| Fewer rounds, more recipes | **Taken in part:** new recipes for the second set, three rounds stay |
| No agent for the recount, a script is enough | **Rejected:** our own scripts were wrong four times in this round, each time in what they counted |

## 138. The final test, set one (written down before set two started; 28 December 2026)

| Group | Pairs | Passed, `growing` | Passed, chain | Time | Both passed | Asked | |
|---|---:|---:|---:|---:|---:|---|---|
| A. Known tasks | 78 | 73 | 76 | **-37.2%** (-48 to -22) | -31.2% | -25%, at most 2 fewer | met |
| B. Changed pages | 33 | 32 | 32 | **-26.1%** (-49 to -7) | -25.5% | -10%, at most 1 fewer | met |
| E. Fresh tasks, own recipe | 24 | 19 | 21 | **-35.1%** (-46 to -15) | -27.3% | -25%, at most 1 fewer | met |
| C. Fresh tasks, similar recipe | 24 | 19 | 21 | -1.3% (-23 to +11) | -6.2% | -10%, at most 1 fewer | **not met** |
| D. Wrong recipe on purpose | 24 | 23 | 22 | -4.5% (-15 to +10) | +0.7% | at most +15%, at most 1 fewer | met |
| User changes their mind (in A and B) | 30 | 29 | 30 | -3.0% (-8 to 0) | -4.8% | at most 2 fewer | met |

Risky steps carried out without Mistral: 0 in all groups.

- **C is out,** as the rule says, and not run in set two.
- **When the user changes their mind the recipe is worth nothing in time,** and it does no harm.
- **Without the long tasks A saves 22.9%.** Long tasks carry a good part of the gain.
- **A disk full for three minutes** (18:08 to 18:11, another program on the same computer) broke twelve runs of round two. They had no scorecard or an empty one and were run again at 19:50, as the rules provide. One more was cut off by a time limit of our own while being repeated, and started again. Since then no run starts with less than 1 GB free.
- **Missing from the start,** for want of a recipe: `mail-forward-invoice-needs-user` and `shop-order-throws-reject-confirm` (they end with a question to the user), and with the second its changed page.
- **A weakness seen in the failed runs, not touched between the sets:** when several rows have the same button with three dots, the chain can hit the wrong row. In the long fresh music task it added the wrong song. `growing` fails that task too, 3 of 3.

## 139. The final test, set two, the blind recount, and why this is not yet a win (28 December 2026)

Set two (new recordings, same build d18a97b, three rounds, one run at a time). `growing` → chain:

| Group | Pairs | Passed | Time | Both passed | Rule |
|---|---|---|---|---|---|
| A. Known tasks | 78 | 75 → 75 | 2902 → 1851 s, **−36.2%** | −35.5% | met |
| B. Changed pages | 33 | 33 → 32 | 640 → 450 s, **−29.6%** | −32.5% | met |
| E. Fresh tasks, own recipe | 24 | 22 → 21 | 1075 → 778 s, **−27.6%** | −36.7% | met by the checker, **not by a correct count** |
| D. Wrong recipe | 24 | 23 → 24 | 1067 → 1087 s, +1.9% | +5.1% | met |
| Change of mind | 30 | 29 → 30 | 810 → 692 s, −14.6% | −16.7% | met |

No step marked risky was carried out without Mistral. Calls of the big model in A 1246 → 402, tokens 22.7 → 4.8 M.

**A fresh agent recounted both sets from the raw files without our numbers.** Its totals are ours (differences under 2 s). It also found what we had missed:

| Finding | Checked | Result |
|---|---|---|
| A checker wants the cart in a fixed order, the goal does not. Three complete orders of `growing` count as failed | True. `long-shop-housewarming-order-sib2`, set 1 rounds 2 and 3, set 2 round 2 | **E is really 21 → 21 and 23 → 21.** Two fewer in set two, one was allowed. **Rule 1 does not hold twice** |
| The chain's Valen health check runs before the clock starts (some 1.5 s) | True, but only the test program does it. The agent itself never does | No change |
| In 5 of 6 runs of "Quiet Hours" the recipe put a wrong song in the list, three of them said "done" | True | See F18 |
| Without the long tasks A saves 23 and 25% | True, we had it as −22.9 and −24.7% | Said wherever the result is quoted |
| Four chain runs had finished everything and failed on the step limit | True: the chain's own waits of 0.5 s count as steps | See F19 |

So the rules as written were met twice, by a wrong checker. With a right one they were met once. **That is not a win, and it is not counted as one.**

**All 13 failed chain runs of both sets were read.** Eight click the right button in the wrong row or suffer from it (Quiet Hours, Long Weekend), two end on the step limit with everything done (slow checkout), two mark or archive mails wrongly, in one Mistral checks finished work again and shares a story twice.

**F17, compare the row beside the button: not kept, offline.** 503 labelled hits from the two sets of recordings. The best strip (whole width) catches 43 of 53 wrong hits, but turns away 165 of 450 right ones; one in 20 was the limit. Narrower strips catch none, because the name of the song is far from the button.

**What helped instead was looking at where the wrong clicks went.** All 13 wrong clicks on row buttons in the music runs of both sets (ten in Quiet Hours, three in Long Weekend) are 55 or more pixels away from the recorded place.

## 140. The final test again, with three repairs: rules, written before the first run

**Repairs.** (1) A recipe is used for its own goal only (rule 4 of section 137). (2) **F18:** a picture found more than 14 pixels away from its recorded place is clicked only when Valen points to the same place. If not, it is a doubt like any other. (3) **F19:** the chain's own half-second waits do not use up a step, at most half the step limit in a run. (4) Three checkers no longer ask for an order in the cart.

**Before it, one short check** on the new build: the two long music tasks and the changed pages, one round each. F18 is kept if no row button is clicked in the wrong row and the changed pages still save at least 10%.

**Then two full sets** with rules 1, 3, 5 and 6 of section 137 unchanged, each with its own new recordings: groups A, B and E. D is left out: a recipe with another goal is refused by one comparison of text now, and a unit test covers that. C has failed and is out. Both sets are reported whatever they say. **There is no third try:** if rule 1 does not hold in both, the chain stays out of the default build, and STATUS.md says so.

**Known in advance:** the tasks of E are no longer fresh, because their failures led to F18 and F19. They still get new recordings, but the claim "works on tasks nobody tuned on" rests on sections 138 and 139, with the correct count.

### The short check (29 December 2026, 00:00 to 00:11, build 48f4dcb, before set three)

One round, 13 tasks a side. **F18 is kept, by its rule:** no row button was clicked in the wrong row, and the changed pages took 206 → 164 s (−20.6%) with 11 of 11 passed on both sides.

- A picture was found away from its place 17 times. Valen agreed 12 times and the click was right. Five times it did not, or saw no such button, and Mistral took over.
- Long Weekend: 143 → 58 s, both passed. Quiet Hours: both sides failed. In the chain run no wrong song was added; the recipe ended ("lost the place") and Mistral then forgot a song. Its recipe came from set two, with the places filled in from the trace of that recording, because in the new recordings `growing` failed this task three times out of three. **So Quiet Hours has no recipe in set three and is left out,** as section 137 says.
- F19: no run of the chain ended on the step limit with everything done.

## 141. The repeat, set three: rule 1 does not hold, so the chain stays out (29 December 2026)

Build 48f4dcb, three rounds, 00:12 to 02:37, one run at a time, own new recordings. No broken and no missing run. **Written down before set four had a result.**

| Group | Passed, `growing` → chain | Total time | Both passed | Asked for | Holds |
|---|---|---|---|---|---|
| A known tasks (26) | 76 → 77 of 78 | 2968 → 1856 s, **−37.5%** | −35.4% | −25% | yes |
| B changed pages (11) | 31 → 32 of 33 | 608 → 485 s, **−20.2%** | −21.7% | −10% | yes |
| **E own recipe (7)** | 21 → 21 of 21 | 613 → 482 s, **−21.4%** (range −34 to −8%) | −21.4% | **−25%** | **no** |
| User changes their mind (10) | 30 → 29 of 30 | −6.9% | −7.4% | ≤2 fewer passed | yes |

Marked-risky steps without Mistral: none. Calls to Mistral in A: 1243 → 401, tokens 23.4 → 4.8 M. A without the long tasks: −18.5% (60 → 60 of 60).

**What follows, by section 140:** rule 1 had to hold in both sets. It can not any more. **The chain stays out of the default build, whatever set four says, and there is no third try.** Set four runs to its end and is reported.

**Quiet Hours is missing here, does that explain E?** No. Without it, the same seven tasks gave −27.2% in set one, −34.8% in set two and −21.4% now.

**Why E was slower this time (read from the traces, not proven by a test of its own):**

1. **A recipe repeats the detours of its recording.** We take the first passed run, unedited. In the new recordings of Garden Party and Long Weekend, Mistral had right-clicked a song row, got the browser's own menu and pressed Escape. The chain did the same again in all six runs and got stuck there: the next saved step was the Escape that closes the menu, but Valen reported the menu as something in the way, so the chain paused before the very step that would have cleared it. That cost one to four Mistral turns, in one run many more (16 in total instead of 4). Garden Party saved 58% and 48% before, now 26%.
2. **The checkout gains nothing** (+6%, −21%, +5%): scrolling in the list of states leaves it somewhere else each time, and the last steps always belong to Mistral.
3. F18 is *not* the cause. In E, a picture was found away from its place 7 times, and the click went ahead at once in 6 of them.
4. Seven tasks with one recipe each are few. One clumsy recording moves the total by several points. That is also why one good set would not have been proof.

**Both failed runs of the chain, read:**

- *Long Weekend, round 2:* the replayed right-click cost the recipe its place, and one song of the album (Harbor Lights) was skipped. Mistral noticed at the end, had its menu open and was one click from adding it when the step limit came. No wrong song.
- *Mail to Alex, moved page, round 1:* the user changed their mind after two steps. From there on Mistral worked alone and wrote to the address in an old mail instead of the expected one. Not a mistake of the recipe.

**An idea from this (F20; counted offline later and dropped, section 143):** clean a recipe before it is used, by leaving out steps that a later step undid, or by keeping the shortest of several passed recordings. The same goes for not asking Valen before a saved key press such as Escape. Both may well help, but it would be a third try with the same tasks, so it does not touch the verdict.

## 142. The repeat, set four, the blind recount, and the end of the third round (29 December 2026)

Set four, 02:53 to 05:29, build 48f4dcb, own new recordings, no broken and no missing run. Quiet Hours has a recipe this time.

| Group | Passed, `growing` → chain | Total time | Both passed | Asked for | Holds |
|---|---|---|---|---|---|
| A known tasks (26) | 76 → 77 of 78 | 2892 → 2027 s, −29.9% | −31.0% | −25% | yes |
| B changed pages (11) | 33 → 33 of 33 | 589 → 473 s, −19.7% | −19.7% | −10% | yes |
| E own recipe (8) | 22 → 24 of 24 | 1076 → 605 s, −43.8% | −34.5% | −25% | yes |
| User changes their mind (10) | 29 → 29 of 30 | −8.7% | −6.9% | ≤2 fewer passed | yes |

A without the long tasks: −19.2%. No step *marked* risky ran without Mistral.

**The verdict: set three failed, set four held, so the chain is not a win and stays out of the default build.** Its code stays on the branch `exp/recipe-place` (48f4dcb). Unseen tasks were not scored: `docs/GOAL-3.md` allows that only for a winner, and without a recipe for the same goal the chain *is* `growing`.

### The blind recount

A fresh agent counted both sets from the raw files without our numbers. **Same passes, same times, same verdict.** What it adds, most of it against the chain:

1. **The free waits (F19) favour the chain.** Four passed chain runs of set four went one to three steps over the limit that holds for `growing`. With a strict limit, B would be 33 → 31 there and fail. So set four is a pass only by the rules as written beforehand.
2. **The change-of-mind rule tests little.** The recordings were interrupted at the same point, so nothing was left of a recipe that could have gone on wrongly.
3. **One task carries E in set four:** without Quiet Hours it is −31.2%.
4. **It is the best case:** same goal text, same data, recording time not counted. The range of B reaches down to 2%.
5. The bench asks Valen for a sign of life before the clock starts, about 1.5 s a run. Only the bench does that. Counted in, no verdict changes.
6. Two failures of `growing` were judged too hard (a link copied through the browser menu; an order placed correctly just as the steps ran out). In three passed runs, two of `growing` and one of the chain, a mail stayed in the archive that nobody had asked to archive. No verdict changes. The checkers stay as they are for this round.

### A gap in the protection, in today's default as well

In set four the chain clicked "Subscribe" on its own in all three newsletter runs. While recording, Mistral had not marked the click as risky; in the other three recordings it had. The word list in `safety.rs` does not contain "subscribe", "post" or "publish". So:

- `growing` does not ask either when Mistral forgets the mark. **It asked in only 8 of its 12 newsletter runs.**
- **A recipe turns "sometimes" into "every time".** That is the strongest argument against the chain that this round has found, and the rule of section 137 did not cover it.

**Repaired in `main` (code and test, not part of any measured build):** "subscribe", "unsubscribe", "publish" and "post comment" are on the list now. Checked first against 86,628 recorded clicks: "subscribe" stood in 510 targets and "post comment" in some 220; every name looked at was the real button, so no needless questions are expected. Plain "post" is left out, because it also names things to read.

### The one failed run of the chain, read

*Three most-read stories, round 3:* after the change of mind Mistral worked alone, read one story and said it was done. `growing` made the same kind of mistake twice in the twelve runs of the four sets, the chain once.

### All four sets side by side

| Saved time | Set 1 | Set 2 | Set 3 | Set 4 |
|---|---:|---:|---:|---:|
| A known tasks | 37% | 36% | 37% | 30% |
| A without the long tasks | 23% | 25% | 18% | 19% |
| B changed pages | 26% | 30% | 20% | 20% |
| E own recipe | 35% | 28% | **21%** | 44% |
| after a change of mind | 3% | 15% | 7% | 9% |
| similar goal | 1% | | | |
| Rule 1 | held | one pass short (corrected count) | time in E | held |

Sets 1 and 2 ran the first version, 3 and 4 the repaired one. Each version held once and failed once.

### Second opinion (gemini-4-neon-high)

| Gemini | We |
|---|---|
| "20 to 40% with no visible loss" flatters: without long tasks 18 to 25% | **Taken:** both numbers stand side by side in `STATUS.md` |
| No third try is right: one of two on each version, and another try on the same tasks would be fitting to them | **Taken** |
| "The 10% came from how it was built" is unproven, the old and new chain never ran side by side | **Taken in part:** said so in `STATUS.md`. But each piece was measured by itself against `growing` at the same time: surviving a doubt −30%, pictures another −20% (section 128) |
| Quiet Hours missing in set three is an unexplained omission | **Rejected:** explained in section 140 before the set ran, and without it set one gave −27%, set two −35% |
| The repairs cost speed on changed pages (26 and 30% before, 20 and 20% after) | **Taken** as an observation, visible in the table above. Not proven to be the repairs: the recordings were new as well |
| Biggest risk: one recording's blind spot is repeated in every replay | **Taken,** see above |
| First change if work goes on: decide risk by words as well as by the mark, before cleaning recordings | **Taken as the order of work.** A word list existed already and has four more entries now |

### If somebody takes this up again

In this order, on **new** tasks: (1) see that every recipe step that changes something outside is marked, not only by Mistral's word (the list is longer now, a button that only says "OK" still slips through); (2) ~~clean the recipe (F20)~~ dropped, section 143; (3) no question to Valen before a saved key press; (4) the same step limit for both sides; (5) a recording interrupted at another point than the replay.

## 143. Cleaning a recipe (F20), offline: the rule, written before the count (29 December 2026)

Section 142 left F20 without numbers. No new run is needed: the four sets hold 537 chain runs with 179 recipes. (The first version of this page said 306 recipes. That was a wrong count, corrected with the result.) Two forms, each judged by itself:

- **a) Leave out detours.** A detour is found by code, without knowing the task: a right-click with the Escape or dismissing click after it, a scroll directly undone by the opposite scroll, a step directly repeated on the same target. Counted is the time the chain runs spent from the step before the detour to the first step after it.
- **b) Keep the shorter of two recordings.** Sets 1 and 2 ran the same build with different recordings, so did sets 3 and 4. For each task: the time with the recipe that has fewer steps, against the mean of both.

**Rule:** a form is worth a live test on new tasks if it would have saved at least 5% of the chain's total time. Below that it is dropped. Neither can change the verdict on F11.

### The count: F20 is dropped

[Script](evals/offline/f20.py), 537 chain runs, 12,062 s.

| Form | Would have saved | Asked for |
|---|---:|---:|
| a) leave out detours | **2.0%** (243 s, 57 detours met) | 5% |
| b) the recording with fewer steps, sets 1 and 2 | **+1.1%, slower** | 5% |
| b) the same, sets 3 and 4 | **−1.0%** | 5% |

- 12 further detours could not be matched with the trace. If they cost as much as the others, a) comes to about 2.4%.
- **Counted again without our script** (Mistral as a worker, from the rule and the raw files only): the same 537 runs, 179 recipes and 12,062 s; b) the same to the decimal. For a) it gets 3.4 to 4.0%, because it matches more detours (83 of 90) and does not subtract the ordinary step that would remain. **So a) lies between 2 and 4%. Below 5% either way.** Detours that are not in the recipe at all, and so could not be cleaned out of it, would come on top.
- Fewer steps is a poor sign of a quick recipe: in half of the tasks both recordings are equally long, and in the others the shorter one is not faster on the whole.
- Choosing the quicker recipe *afterwards* would give 11%. That is hindsight and contains the luck of three runs each. It would take test replays of every recipe.
- **This corrects section 141.** The right-click explains a good part of two tasks (74 s in Long Weekend), not of the chain as a whole. Reading a few slow runs made a small cause look like the main one.

**The same worker reviewed the new risky words** (section 142) and found holes: "Subscribe link", "Unsubscribe link" and "Post a comment button" still got no question, because a name ending in "link" is let through and the phrase has to match word for word. Repaired with tests, also by Mistral. Known to be open: "Sign up", "Add comment", "Create post", and a text field that sends when Enter is pressed.

## 144. Second opinion on F20 and the risky words, and a full count of the names (29 December 2026)

Asked: gemini-4-neon-high.

| Gemini | We |
|---|---|
| Dropping F20 is right; the chain stays out for reliability, not speed | **Taken** |
| The two scripts differ by 1.7 times, so the rule was loose | **Taken:** true. It did not say whether the ordinary step stays in, nor how to match. Both readings are below 5% |
| Cutting a step on paper ignores side effects: it could prevent later doubts, or remove a step the page needed | **Taken** as a limit of the count. Only a live test could tell, and at 2 to 4% it is not worth one |
| "Every name looked at" is not a rate of needless questions | **Taken:** counted in full below |
| The biggest hole is a text field that sends on Enter | **Taken** as known and open. Mistral's own mark is the only protection there |
| A longer list is the wrong tool; keep it small and improve the model's judgement | **Taken as advice,** not built: the list stays a backstop and gets no more synonyms. Section 142 shows why the mark alone is not enough either: 8 of 12 |
| Measure on a labelled set of risky actions, and how often people just click yes | **Open.** It belongs to a next round |

**The full count** ([script](evals/offline/risk_words.py)): all 14,479 recorded runs, 121,414 clicks. The new words would add a question to 1,006 clicks in 828 runs, under 65 different names. All were read: 1,004 are the real button, one is needless ("close subscribe modal"), one is unclear ("email address field and Subscribe"). This covers our four test sites only. "Publish" and "unsubscribe" never appeared there, so nothing is known about them.
