def kind(v):
    match v:
        case 1:
            return "one"
        case _:
            return "other"


print(kind(1))
