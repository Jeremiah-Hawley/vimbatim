Repair extraction artifacts in the selected text, or the current card if nothing is selected. Never reword.

Read only the body paragraphs involved, with `read_document` and that paragraph range. Fix only:

- broken hyphenation (`envi- ronment` becomes `environment`)
- stray line-break spaces and doubled spaces
- ligature junk (`ﬁ` becomes `fi`, `ﬂ` becomes `fl`)
- mis-decoded quotes and dashes (`â€™` becomes `’`)

Never change words, spelling, punctuation choices or bracketed notes: `[Table Omitted]` stays.

Make one `replace_text` call per paragraph that changes. Skip paragraphs that need nothing. Don't repeat the document text back.

Reply with the number of fixes only.
