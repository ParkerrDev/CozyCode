---
name: organize-threads
description: Organize CozyCode threads by project or topic. Use when asked to tidy the sidebar, group chats, suggest better conversation titles or match unassigned chats to repositories. Also use for missing or hard-to-see project icons.
---

# Organize threads

## Project icons

For an icon repair, skip the organization draft. Check `list_threads` for project folders and explicit icon links. An empty link lets CozyCode discover artwork automatically. Check what it displays, including any favicon linked from the project's page. Leave a working icon alone, even when a larger logo is available.

For missing or illegible icons, check each root for the project's own app icon, favicon or brand mark. Avoid screenshots and dependency logos. Verify the artwork at sidebar size on dark and light backgrounds. Prefer a visible variant when a silhouette disappears on dark. Leave projects without artwork on automatic initials.

Use `update_project` with `change` set to `identity`, the project ID and the verified absolute `icon` path inside its checkout. To restore automatic discovery, pass an empty string for `icon`. Preserve project choices and thread overrides unless explicitly asked to change them. Recheck with `list_threads`. Never move a thread, rename a project or change folders to fix an icon.

## Grouping and titles

Use CozyCode's `show_in_window` with `{"page":"organize_threads"}`. If the person gave grouping or naming preferences, include their words in the optional `organizer_request` field. This opens an editable draft in a separate thread. Leave sending, reviewing and applying changes to the person. Never move or rename threads directly as part of this review.

If the page is unavailable on an older version, use `show_in_window` with `{"page":"prompts"}` and point to Organize threads. Without the tool, point to **Sidebar > More > Organize threads** or a prompt starting with `$organize-threads`. Sending shares short excerpts across projects with the chosen provider. The desktop checks the suggestions and offers Undo.
