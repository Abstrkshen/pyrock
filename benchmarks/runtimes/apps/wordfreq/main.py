def words(n):
    out = []
    seed = 12345
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) % 2147483648
        out.append("w" + str(seed % 5000))
    return out


def count(ws):
    freq = {}
    for w in ws:
        freq[w] = freq.get(w, 0) + 1
    return freq


freq = count(words(1_500_000))
top = sorted(freq.items(), key=lambda kv: (-kv[1], kv[0]))[:3]
print(len(freq), top)
