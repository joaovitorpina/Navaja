| darwin-arm64, macOS 26.7.2 | sudo lsof PID | probe as the user: so_last_pid | probe as root: so_last_pid |
|---|---|---|---|
| user-tcp (tcp 127.0.0.1:47201, as user) | 1462 | 1462 (right), e_pid 0, uid 501 | 1462 (right), e_pid 0, uid 501 |
| root-tcp (tcp 127.0.0.1:47202, as root) | 1471 | 1471 (right), e_pid 0, uid 0 | 1471 (right), e_pid 0, uid 0 |
| user-udp (udp 127.0.0.1:47203, as user) | 1464 | 1464 (right), e_pid 0, uid 501 | 1464 (right), e_pid 0, uid 501 |
| root-udp (udp 127.0.0.1:47204, as root) | 1470 | 1470 (right), e_pid 0, uid 0 | 1470 (right), e_pid 0, uid 0 |

Root listeners' PIDs read without root: PASS on darwin-arm64
