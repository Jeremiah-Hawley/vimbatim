Cut a debate card from the article the user gives you. The article may be pasted below, given as a link (fetch it if web access is on), or already sit in a document. Put the card where the user asks; if they don't say, put it after the paragraph their cursor is in, in the active document. If the user gives a tag, insert it first, directly above the citation, and style it `tag`.

Follow these seven steps in order.

**Hand off the menial work if you're an expensive model.** If you are a large, expensive model (such as Opus 5.5 or GPT 6 Sol) and your harness can start subagents (in Claude Code, the `Task` tool), do steps 1–3 yourself, then give steps 4–7 for each card to a cheap subagent (such as Sonnet 5.5, or GPT 6 Luna). Underlining and highlighting are many small, mechanical edits, and a cheaper model does them well for a fraction of the cost. Give each subagent everything it needs, because it can't see this conversation: the document name, the card's paragraph numbers, the argument and the key claims and warrants you found in step 3, and the full text of steps 4–7 below. Subagents can cut different cards at the same time, because underlining and highlighting don't change paragraph numbers; never let two work on the same card, and don't insert or delete paragraphs while they run. When they finish, read the cards back and check them against steps 5–7 yourself. If you're already a cheap model, or you can't start subagents, do every step yourself.

1. **Create the citation.** Write one line in this form:

   `Lastname YY [Author Full Name, author qualifications, full publication date, article or book title, publisher name, link]`

   `YY` is the two-digit year published. Use only facts the source states; if a field is unknown, leave it out rather than guess. Only the text before the square brackets gets the cite style: call `apply_style` with style `cite` and `text` set to exactly that part, for example `Smith 24`. Everything in the brackets stays normal text.

2. **Paste the article.** With `insert_paragraphs`, insert the citation line, then one empty paragraph, then the article's paragraphs in order. Keep each of the article's paragraphs as one paragraph; don't merge, split, reword or trim them unless the user asks. Re-read the document afterwards to get the new paragraph numbers.

3. **Find the argument.** Work out what the card is being used to argue (from the tag, or from what the user said). Note the key claims the evidence makes for that argument and the warrants behind them. Do this in your head; don't write it into the document.

4. **Underline.** Underline whole sentences so that every important claim and warrant is underlined, and no more sentences than that. Use `apply_style` with style `underline`, `text` set to the exact sentence, and `occurrence` if the sentence's text appears more than once in the paragraph.

5. **Emphasise (box) sparingly.** Emphasis draws a box around words, and it only works if it's rare: when too much is boxed, nothing jumps out. The bar is high. Box only the key words, the handful that carry the card's argument on their own: the impact, the decisive claim, the one word a judge must not miss. Usually that's one to four words per paragraph, and many paragraphs need none.
   - Box single words or very short phrases (two or three words at most), never a whole clause or sentence.
   - Don't box filler, hedges, transitions, or a word that merely repeats a claim you've already boxed.
   - Boxing a key word is still worth it when it won't be highlighted or read aloud, so a judge reading the card sees it.

   Use `apply_style` with style `emphasis` and `text` set to the exact words. When unsure whether a word clears the bar, leave it unboxed.

6. **Highlight the words that make the argument.** Highlighted alone, the card must still make its whole argument: someone hearing only those words should get every key claim, the warrant behind each one, and why it matters. Within that, use as few words as you can. Pick out the words with style `highlight`, one short phrase at a time, not whole sentences or lines. Most underlined sentences that carry a claim or warrant should end up with some highlighting. As a rough guide, expect about a quarter to a third of the underlined text to be highlighted, in runs of a few words separated by gaps; go higher if the argument would otherwise be lost.
   - Skip words a listener doesn't need: articles (`the`, `a`), helping verbs, qualifiers, and connecting phrases. `Rising temperatures will very likely cause the extinction of most species` reads as `temperatures cause extinction of most species`.
   - Read in order, the highlighted words must make sense to someone listening; they don't have to be perfectly grammatical.
   - You may highlight only part of a word when that reads better aloud.
   - Short or common words often repeat in a paragraph, so pass `occurrence` to pick the right one.

7. **Check the highlighting.** Read only the highlighted words, in order, out loud in your head. First check that nothing is missing: if a key claim, a warrant or the impact doesn't come through, or the words don't make sense without the rest of the card, highlight more. Then look for ways to say the same content with fewer highlighted words; if any whole sentence or line is still highlighted, cut it down to the words it needs. Never cut so far that a claim or warrant is lost. The usual gain is un-highlighting a phrase that repeats a claim or warrant already highlighted earlier. To un-highlight, call `apply_style` with style `highlight`, the exact words as `text` and `remove` set to true; underline and emphasis stay. Then check the boxed words against step 5's bar, and unbox any that don't clear it the same way, with style `emphasis`.

When you finish, tell the user in two or three sentences what the card argues and roughly how many words are highlighted.
