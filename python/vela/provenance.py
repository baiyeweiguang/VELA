"""Resolve source metadata collected by the Rust compiler."""


def describe(result, data, index, *, brief=False):
    """Enrich a single live or offline lookup without expanding the entire map."""
    if not data:
        return result
    number = data["elements"][index]
    if number is None:
        return result
    if type(number) is not int or number < 0:
        raise ValueError("Invalid drawing instance in the manifest")
    row = data["instances"][number]
    header = row["header"]
    if type(header) is not int or header < 0:
        raise ValueError("Invalid field source in the manifest")
    path = []
    frame = row["frame"]
    while frame:
        if type(frame) is not int or frame < 1:
            raise ValueError("Invalid expansion path in the manifest")
        parent, values = data["frames"][frame - 1]
        if type(parent) is not int or not 0 <= parent < frame:
            raise ValueError("Invalid expansion parent in the manifest")
        path.append(values)
        frame = parent
    loops = []
    depth = 0
    for values in reversed(path):
        if "args" in values:
            result["calls"][depth]["args"] = values["args"]
            depth += 1
        elif not brief:
            loops.append(dict(values, depth=depth))
    if brief:
        return result
    result.update(instance=number, instances=row["instances"],
                  callsite_instances=row["callsite_instances"], fields=data["headers"][header])
    if loops:
        result["loops"] = loops
    return result
