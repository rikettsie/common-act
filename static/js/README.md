# Scripts

| File | What | Licence |
|---|---|---|
| `forms.js` | ours: marks edited fields; on edit forms (`data-track-changes`) keeps the save button inactive until something changes, and asks before leaving with unsaved changes | this repository's |
| `htmx.min.js` | htmx 2.0.11, from the npm package `htmx.org` (`dist/htmx.min.js`); the tarball was checked against the registry's sha512 integrity | Zero-Clause BSD (`LICENSE-htmx.txt`) |

htmx is configured in `templates/base.html` (`htmx-config` meta): no eval,
no inline indicator styles (both would break the content security
policy), and 422 responses swapped like successes so form errors show in
place. Every action still works without JavaScript: htmx only updates
part of the page instead of reloading it.
