Cut a debate card from the article the user gives you. The article may be pasted below, given as a link (fetch it if web access is on), or already sit in a document. Put the card where the user asks; if they don't say, put it after the paragraph their cursor is in, in the active document. If the user gives a tag, insert it first, directly above the citation, and style it `tag`.

Follow these steps in order.

1. **Create the citation.** Write one line in this form:

   `Lastname YY [Author Full Name, author qualifications, full publication date, article or book title, publisher name, link]`

   `YY` is the two-digit year published. Use only facts the source states; if a field is unknown, leave it out rather than guess. Never put a placeholder such as `Author` in a cite: if the byline isn't on the page, search for it before going on.

2. **Paste the article.** With `insert_paragraphs`, insert the citation line, then one empty paragraph, then the article's paragraphs in order. Keep each of the article's paragraphs as one paragraph; don't merge, split, reword or trim them unless the user asks. If the article is already in a document, use `copy_paragraphs` instead of retyping it. The reply gives the new paragraph numbers, so don't read the document back. Then call `apply_style` with style `cite` and `text` set to only the part before the square brackets, for example `Smith 24`.

3. **Find the argument.** Work out what the card is being used to argue (from the tag, or from what the user said). Note the key claims the evidence makes for that argument and the warrants behind them. Do this in your head; don't write it into the document.

4. **Mark up the card: underline, emphasise, highlight.** If you can start subagents (in Claude Code, the `Task` tool), give this to one per card with `model` set to `haiku`, unless you are Haiku yourself. The subagent can't see this conversation, so its prompt is just these four things, never the article text: "Call read_skill with name cut-style and follow it", the document name, the card's first and last body paragraph numbers, and the argument, claims and warrants from step 3. Tell it not to start subagents of its own. Subagents can cut different cards at once, because marking doesn't change paragraph numbers; never give two the same card, and don't insert or delete paragraphs while they run. Each replies with the words a listener would hear. Judge that reply against your claims and warrants; don't read the card back. If something is missing, read only that paragraph and fix it with one `mark_card` call. To keep a long linked article out of your own context, you may instead give a subagent the whole cut: tell it to call `read_skill` with name `cut` and do every step itself, without subagents. Those subagents insert paragraphs, so run them one at a time, never together. If you can't start subagents, call `read_skill` with name `cut-style` and follow it.

When you finish, tell the user in two or three sentences what the card argues and roughly how many words are highlighted.
