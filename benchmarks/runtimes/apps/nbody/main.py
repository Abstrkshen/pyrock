def energy(bodies):
    e = 0.0
    for i in range(len(bodies)):
        x, y, z, vx, vy, vz, m = bodies[i]
        e += 0.5 * m * (vx * vx + vy * vy + vz * vz)
        for j in range(i + 1, len(bodies)):
            x2, y2, z2 = bodies[j][0], bodies[j][1], bodies[j][2]
            dx, dy, dz = x - x2, y - y2, z - z2
            e -= m * bodies[j][6] / (dx * dx + dy * dy + dz * dz) ** 0.5
    return e


def advance(bodies, dt, steps):
    n = len(bodies)
    for _ in range(steps):
        for i in range(n):
            for j in range(i + 1, n):
                dx = bodies[i][0] - bodies[j][0]
                dy = bodies[i][1] - bodies[j][1]
                dz = bodies[i][2] - bodies[j][2]
                d2 = dx * dx + dy * dy + dz * dz
                mag = dt / (d2 * d2 ** 0.5)
                mi, mj = bodies[i][6], bodies[j][6]
                bodies[i][3] -= dx * mj * mag
                bodies[i][4] -= dy * mj * mag
                bodies[i][5] -= dz * mj * mag
                bodies[j][3] += dx * mi * mag
                bodies[j][4] += dy * mi * mag
                bodies[j][5] += dz * mi * mag
        for b in bodies:
            b[0] += dt * b[3]
            b[1] += dt * b[4]
            b[2] += dt * b[5]


bodies = [
    [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 39.47],
    [4.84, -1.16, -0.10, 0.606, 2.81, -0.02, 0.037],
    [8.34, 4.12, -0.4, -1.01, 1.82, 0.008, 0.011],
    [12.89, -15.11, -0.22, 1.08, 0.868, -0.01, 0.0017],
    [15.37, -25.9, 0.179, 0.979, 0.594, -0.034, 0.002],
]
advance(bodies, 0.01, 200000)
print(f"{energy(bodies):.6f}")
