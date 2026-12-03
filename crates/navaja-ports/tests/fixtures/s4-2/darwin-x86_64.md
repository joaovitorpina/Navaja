| darwin-x86_64, macOS 15.7.9 | sudo lsof PID | probe as the user: so_last_pid | probe as root: so_last_pid |
|---|---|---|---|
| user-tcp (tcp 127.0.0.1:47201, as user) | 1371 | 1371 (right), e_pid 0, uid 501 | 1371 (right), e_pid 0, uid 501 |
| root-tcp (tcp 127.0.0.1:47202, as root) | 1379 | 1379 (right), e_pid 0, uid 0 | 1379 (right), e_pid 0, uid 0 |
| user-udp (udp 127.0.0.1:47203, as user) | 1373 | 1373 (right), e_pid 0, uid 501 | 1373 (right), e_pid 0, uid 501 |
| root-udp (udp 127.0.0.1:47204, as root) | 1380 | 1380 (right), e_pid 0, uid 0 | 1380 (right), e_pid 0, uid 0 |

Root listeners' PIDs read without root: PASS on darwin-x86_64
