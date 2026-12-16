Write a full cite from a link. The URL is the selection or the cursor's line.

Fetch the page if web access is on; otherwise tell the user web access is off and stop. Write one line in the cut skill's cite format:

`Lastname YY [Author Full Name, author qualifications, full publication date, article title, publisher name, link]`

`YY` is the two-digit year published. Use only facts the page states. Leave out an unknown field rather than guess; never write a placeholder such as `Author`. If the byline isn't on the page, search for it first.

Replace the URL with the cite using `replace_text`, then call `apply_style` with style `cite` and `text` set to only the part before the square brackets, for example `Smith 24`.

Reply with the cite's short form only.
