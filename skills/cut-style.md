Mark up a card: underline, emphasise and highlight its body. You need the document name, the body's paragraph numbers, and the argument, claims and warrants the card must make. (The cut skill covers the whole card; start there if the article isn't in the document yet.)

Do this yourself: never start subagents of your own. Read the body once, with `read_document` and that paragraph range. Decide all the marking, then make **one** `mark_card` call covering every paragraph. Never mark one phrase at a time, and don't read the card again afterwards.

For each paragraph give three lists of strings, copied exactly from the paragraph and in the order they appear:

- `underline`: every important claim and warrant, and nothing else. Underline the claim, not the sentence: start at the first word that carries it and stop where it ends, leaving out setup, framing, bibliographic asides and clauses about something else. If a sentence makes its point only in its back half, underline only that half. One sentence may need two runs with an aside left bare between them. Sentences that only define a term, name a book or set the scene get nothing; a card often opens with two or three untouched sentences. For a long run write its first few words, `...`, its last few words.
- `emphasis`: draws a box, and only works if rare: when too much is boxed, nothing jumps out. Box only the key words that carry the argument on their own (the impact, the decisive claim, the one word a judge must not miss), three or four boxes in a whole card is normal, in single words or phrases of two or three words at most, never a whole clause or sentence. Don't box filler, hedges, transitions, or a repeat of a claim already boxed. A key word is still worth boxing when it won't be read aloud, so a judge sees it. Many paragraphs need none. If unsure, leave it out.
- `highlight`: the words read aloud, so they must stand on their own as continuous, intelligible speech, not a scattering of keywords. Heard alone, they must make the whole argument: every key claim, the warrant behind each, and why it matters. Highlight everything the claim needs from the underlined text and drop only what a listener can lose: articles, helping verbs, hedges, qualifiers, citations and connecting filler. `Rising temperatures will very likely cause the extinction of most species` reads as `temperatures cause extinction of most species`. Expect around half of the underlined words, in runs of several words with short gaps; a run may cover a whole clause. It needn't be grammatical, but must make sense to a listener.
- Cut words mid-word whenever the shorter form reads better aloud, and do it freely: highlight `overwhelmed by tech` and leave `nologies` out, or take `los` out of `losing`.
- A paragraph may be underlined with nothing highlighted: a line worth showing a judge but not worth speech time. Give it `"highlight": []`.

Example, for the paragraph `Some disagree. However, rising temperatures will very likely cause the extinction of most species, because habitats cannot shift fast enough.`

```json
{"paragraph": 7,
 "underline": ["rising temperatures ... fast enough."],
 "emphasis": ["extinction"],
 "highlight": ["temperatures", "cause", "extinction of most species", "because habitats cannot shift fast enough"]}
```

The reply shows, for each paragraph, what is `heard`. Read those lines in order as one speech:

- Every claim, warrant and the impact must come through without the rest of the card. If one is missing, highlight more.
- Where the speech stumbles (a missing verb, a dangling preposition, a pronoun with nothing to refer to), extend or trim a run; don't drop the claim.
- Take out any run that only repeats a claim or warrant already highlighted earlier.
- Unbox anything that doesn't clear the emphasis bar.

To fix a paragraph, call `mark_card` once more with just the lists you're changing: each list you give must be complete and replaces that marking, a list you leave out stays as it is, and `[]` clears it. One round of fixes is normally enough.

If the call fails because the document changed, send the same call again; don't re-read unless it then reports text it can't find.

Finish by replying with only the final `heard` lines and the highlighted word count. If someone else gave you this task, that reply is all they see.
