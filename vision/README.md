# CozyCode Vision

Open [index.html](index.html) or the standalone file at `target/CozyCode-Vision.html`.

- Click a feature name to see its tasks. **To do** shows just the unfinished work. **Expand all** opens every visible list.
- A green check means all the tasks in that feature are checked. A dash means some are done. The progress bar counts complete features.
- Check a feature to change all its tasks. **Undo** or Ctrl/Cmd + Z restores the previous selection, including partial progress.

Changes stay in the browser for that page. The eleven original goal choices carry over to their matching tasks. The old review data stays untouched in browser storage. The standalone page contains no conversation IDs, approval records or test logs.

## Updating the checklist

Edit [features.js](features.js). Each task has a unique, stable key, a starting checkmark and a label. Keep the key when rewording or regrouping a task. Rebuild with `python3 vision/build.py` from the project root.

Starting checks reflect the [guide](../GUIDE.md), [integrations](../integrations/README.md), [actions review](../docs/actions-review.md) and project code. Open tasks include work still to verify. The checklist summarizes the [release goals](../docs/goal.md). It does not certify a release or update itself from test results.
