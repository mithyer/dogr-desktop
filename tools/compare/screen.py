# A fixed test screen for the pixel comparison: static, no cursor, no timing.
import sys, time
w = sys.stdout.write
w("\033[2J\033[H\033[?25l")
w("0123456789" * 8 + "\r\n")
w("The quick brown fox jumps over the lazy dog. 0123456789 ()[]{}<>=+-*/\\|_~^&%$#@!?\r\n")
w("\033[1mBold text\033[0m \033[3mItalic text\033[0m \033[1;3mBold italic\033[0m \033[4munderline\033[0m \033[9mstrike\033[0m \033[2mdim\033[0m \033[7mreverse\033[0m\r\n")
w("".join(f"\033[{30+i}mcolor{i} \033[0m" for i in range(8)) + "".join(f"\033[{90+i}mbr{i} \033[0m" for i in range(8)) + "\r\n")
w("".join(f"\033[4{i}m  b{i}  \033[0m" for i in range(8)) + "".join(f"\033[10{i}m  B{i}  \033[0m" for i in range(8)) + "\r\n")
w("".join(f"\033[48;2;{x*4};{255-x*4};128m \033[0m" for x in range(64)) + "".join(f"\033[48;5;{16+x*3}m \033[0m" for x in range(16)) + "\r\n")
w("box: \u250c\u2500\u2500\u252c\u2500\u2500\u2510 \u2502  \u2502  \u2502 \u251c\u2500\u2500\u253c\u2500\u2500\u2524 \u2514\u2500\u2500\u2534\u2500\u2500\u2518 \u256d\u256e\u256f\u2570 \u2550\u2551\u2554\u2557\u255a\u255d\r\n")
w("blocks: \u2580\u2584\u2588\u258c\u2590\u2591\u2592\u2593 \u2581\u2582\u2583\u2584\u2585\u2586\u2587\u2588 \u2596\u2597\u2598\u259d\r\n")
w("cjk: \u7ec8\u7aef\u683c\u5b50\u5bf9\u9f50\u6d4b\u8bd5 \u65e5\u672c\u8a9e \ud55c\uae00 mixed a\u4e2db\u6587c\r\n")
w("emoji: \U0001f436 dog \U0001f9b4 bone \u2764 heart\r\n")
w("braille: \u280b\u2819\u2839\u2838\u283c\u2834\u2826\u2827\u2807\u280f\r\n")
w("ops: -> => == != <= >= === !== www :: ||| /* */ // <!-- -->\r\n")
for i in range(13, 15):
    w(f"{i:2} " + "".join(chr(0x41 + (i * 7 + j) % 26) for j in range(60)) + "\r\n")
# Rows 14 to 18: every underline style, coloured and faint ones, combined with a strike-through, on blanks,
# on wide characters and on box characters, and on a coloured background.
w("".join(f"\033[4:{n}m{name}\033[0m " for n, name in ((1, "single"), (2, "double"), (3, "curly"), (4, "dotted"), (5, "dashed"))) + "\r\n")
w("\033[4;58;2;255;0;0mred\033[0m \033[2;4;58;2;255;0;0mfaint red\033[0m \033[4;9mboth\033[0m \033[1;3;4mbold italic\033[0m\r\n")
w("blank: \033[4m     \033[0m|\033[9m     \033[0m|\033[4:3m     \033[0m|\033[4:4m     \033[0m|\033[4:5m     \033[0m|\r\n")
w("wide: \033[4;9m\u7ec8\u7aef\u683c\u5b50\033[0m \033[4m\u250c\u2500\u2510\u2588\u2584\033[0m \033[4:2m\u65e5\u672c\u8a9e\033[0m\r\n")
w("bg: \033[44;4mblue bg underline\033[0m \033[41;9mred bg strike\033[0m\r\n")
sys.stdout.flush()
time.sleep(100000)
