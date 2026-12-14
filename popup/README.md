# The work popup

Dom wants a small window that always shows what is being worked on. Each PC runs its own.

What Dom asked for:
- always visible, pinned above everything, never hidden behind the game
- only "In progress" and "To do"; finished work is removed, not shown as done
- pull request counts at the top: open, merged, closed

Set up:
1. Copy this folder somewhere that stays, for example `<notes>\board`.
2. Start both scripts (the second one needs `gh` logged in):
   `Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-STA','-ExecutionPolicy','Bypass','-File','<folder>\board.ps1'`
   `Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-File','<folder>\pr-stats.ps1'`
3. Change `board.json` (UTF-8) whenever the work changes. The window reads it every 2 seconds.

Good to know:
- It never takes the focus, so the game keeps running. Drag with the left button, right click closes it.
- It puts itself back on top every 2 seconds with SetWindowPos. Setting `TopMost` again does nothing once a game covered it.
- `pr-stats.ps1` writes `stats.json` every 5 minutes. Do not write that file by hand.
