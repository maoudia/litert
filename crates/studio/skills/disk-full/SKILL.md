---
name: disk-full
description: A disk is full, "No space left on device", or the user asks what is using the space on a Linux server.
---
Run one command at a time with terminal_run, read its result, then go on.

1. `df -h` shows which filesystem is full. `df -i` shows if it ran out of inodes instead.
2. `sudo du -xh --max-depth=1 /MOUNT 2>/dev/null | sort -h | tail -12` on that mount. Repeat inside the biggest folder until you know what fills it.
3. Check the usual causes that match:
   - logs: `du -sh /var/log; journalctl --disk-usage`
   - packages: `du -sh /var/cache/apt /var/cache/dnf 2>/dev/null`
   - containers: `docker system df`
   - deleted files still held open: `sudo lsof +L1 | head -15`
4. Tell the user what takes the space, with sizes, and propose one fix with the command and what it removes. For example `sudo journalctl --vacuum-size=200M`, `sudo apt-get clean`, `docker system prune`, or restarting the program that holds a deleted file.

Never delete, truncate or prune anything until the user says yes. Never remove database files or anything you cannot name.
After a fix, run `df -h` again and report the change.
