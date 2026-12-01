def matmul(a, b, n):
    c = [[0.0] * n for _ in range(n)]
    for i in range(n):
        for k in range(n):
            aik = a[i][k]
            for j in range(n):
                c[i][j] += aik * b[k][j]
    return c


n = 300
a = [[(i * j) % 7 + 0.5 for j in range(n)] for i in range(n)]
b = [[(i + j) % 5 + 0.25 for j in range(n)] for i in range(n)]
c = matmul(a, b, n)
print(f"{sum(sum(row) for row in c):.2f}")
