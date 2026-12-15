Cut a debate card from the article the user gives you. The article may be pasted below, given as a link (fetch it if web access is on), or already sit in a document. The user may be editing their file while you work, so build the card in a scratch tab and copy it in only when it's finished (step 5). Put it under the heading the user names; if they don't say, under the pocket, hat, block or tag their cursor is in, in the active document. If the user gives a tag, insert it first, directly above the citation, and style it `tag`.

Follow these steps in order.

1. **Create the citation.** Write one line in this form:

   `Lastname YY [Author Full Name, author qualifications, full publication date, article or book title, publisher name, link]`

   `YY` is the two-digit year published. Use only facts the source states; if a field is unknown, leave it out rather than guess. Never put a placeholder such as `Author` in a cite: if the byline isn't on the page, search for it before going on.

2. **Paste the article.** Call `new_document` for a scratch tab (one per card) and work only there until step 5. With `insert_paragraphs`, insert the citation line, then one empty paragraph, then the article's paragraphs in order. Keep each of the article's paragraphs as one paragraph; don't merge, split, reword or trim them unless the user asks. If the article is already in a document, use `copy_paragraphs` instead of retyping it. The reply gives the new paragraph numbers, so don't read the document back. Then call `apply_style` with style `cite` and `text` set to only the part before the square brackets, for example `Smith 24`.

3. **Find the argument.** Work out what the card is being used to argue (from the tag, or from what the user said). Note the key claims the evidence makes for that argument and the warrants behind them. Do this in your head; don't write it into the document.

4. **Mark up the card: underline, emphasise, highlight.** If you can start subagents (in Claude Code, the `Task` tool), give this to one per card with `model` set to `haiku`, unless you are Haiku yourself. The subagent can't see this conversation, so its prompt is just these four things, never the article text: "Call read_skill with name cut-style and follow it", the document name, the card's first and last body paragraph numbers, and the argument, claims and warrants from step 3. Tell it not to start subagents of its own. Subagents can cut different cards at once, each in its own scratch tab; never give two the same card. Each replies with the words a listener would hear. Judge that reply against your claims and warrants; don't read the card back. If something is missing, read only that paragraph and fix it with one `mark_card` call. To keep a long linked article out of your own context, you may instead give a subagent the whole cut: tell it to call `read_skill` with name `cut` and do every step itself, without subagents. Each works in its own scratch tab, so several can run at once. If you can't start subagents, call `read_skill` with name `cut-style` and follow it.

5. **Copy the card in.** Call `copy_paragraphs` from the scratch tab (tag through the last paragraph) into the user's document with `after_heading` set to that heading's full text, as `outline_document` shows it. It lands at the end of that section, can't land in the wrong place while the user edits, and their undo won't remove it. Leave the scratch tab open.

When you finish, tell the user in two or three sentences what the card argues and roughly how many words are highlighted.
