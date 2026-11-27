#!/bin/sh
# Waits for the trigger file, records the terminal size, writes 3,000,000 numbered lines, then marks the end and stays alive.
# usage: flood.sh <dir>   (the driver creates <dir>/trigger; this creates <dir>/size and <dir>/done)
while [ ! -e "$1/trigger" ]; do sleep 0.02; done
stty size > "$1/size" < /dev/tty 2>/dev/null
jot 3000000 1
touch "$1/done"
sleep 100000
