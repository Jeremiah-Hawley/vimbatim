Repair the marking on the selected card, or the current card if nothing is selected, after a paste damaged it. Change how it's marked, never what it says.

Read the card's body once with `read_document` and its paragraph range. Then:

- Close marking that stops mid-word or leaves a gap between two marked words.
- Normalize mixed highlight colors to the dominant one.
- Where emphasis has no underline, add the underline.
- Make no new marking choices: don't mark anything that wasn't marked.

Make one `mark_card` call covering every paragraph, each list copied exactly from the paragraph. Don't read the card again afterwards.

Reply with one sentence on what you fixed.
