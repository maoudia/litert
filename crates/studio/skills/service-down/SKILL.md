---
name: service-down
description: A service or app on a Linux server will not start, keeps restarting, crashed or does not answer.
---
Run one command at a time with terminal_run, read its result, then go on. Replace NAME with the service.
Always keep `--no-pager`: without it the command never ends.

1. If the name is unknown: `systemctl --failed --no-pager`
2. `systemctl status NAME --no-pager -l` shows the state and the exit code.
3. `sudo journalctl -u NAME -n 40 --no-pager` shows why. Quote the first error, not the last line.
4. Check only what that error points to:
   - port taken: `sudo ss -ltnp`
   - permission denied or missing file: `ls -l PATH`
   - bad configuration: the program's own test, such as `nginx -t`, `apachectl configtest`, `sshd -t`
   - killed for memory: `free -h; sudo dmesg | grep -i 'killed process' | tail -5`
   - disk: `df -h`
5. Say the cause in one sentence, then propose one fix with its command. Wait for the user's yes before you edit a file, stop a process or restart anything.
6. After the fix: `sudo systemctl restart NAME && systemctl is-active NAME`

For a container use `docker ps -a` and `docker logs --tail 40 NAME` in place of steps 2 and 3.
Do not restart ssh, the network or the firewall without warning that the connection may be lost.
