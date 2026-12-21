BEGIN {
    # Neither `cmd | getline` nor `getline < file` modifies NR or FNR, as in
    # gawk 5.4, mawk and POSIX (posixutils 87e3b020).
    "echo a" | getline x
    print x, NR, FNR
    "echo b" | getline y
    print y, NR, FNR
}
