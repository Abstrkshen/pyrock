def collatz(n):
    steps = 0
    while n != 1:
        n = n // 2 if n % 2 == 0 else 3 * n + 1
        steps += 1
    return steps


best = 0
for i in range(1, 300000):
    best = max(best, collatz(i))
print(best)
