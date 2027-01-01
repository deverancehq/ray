# Shows Ray values in gdb and lldb as `console.write` does. It reads the type
# descriptors of the runtime (runtime/c/ray.h) straight from memory.
import struct

LIMIT = 200


class Reader:
    def __init__(self, read, limit=LIMIT):
        self.read, self.limit = read, limit

    def word(self, at):
        return struct.unpack("<q", self.read(at, 8))[0]

    def string(self, at):
        out = b""
        while not out.endswith(b"\0") and len(out) < 4096:
            out += self.read(at + len(out), 1)
        return out.rstrip(b"\0").decode("utf-8", "replace")

    def data(self, v):
        length = self.word(v + 8)
        shown = self.read(v + 32, min(max(length, 0), 4096))
        return shown, "..." if length > 4096 else ""

    def fields(self, at, variant, depth):
        name = self.string(self.word(variant))
        count, fields = self.word(variant + 8), self.word(variant + 16)
        if not count:
            return name
        shown = []
        for i in range(count):
            field = fields + 24 * i
            value = self.show(self.word(at + 8 * i), self.word(field + 8), depth + 1)
            label = self.string(self.word(field))
            shown.append(f"{label}: {value}" if label else value)
        return f"{name}({', '.join(shown)})"

    def show(self, v, type, depth=0):
        kind, a, b = self.word(type), self.word(type + 16), self.word(type + 24)
        if depth > 16:
            return "..."
        if kind == 1:
            return str(v)
        if kind == 3:
            return repr(struct.unpack("<d", struct.pack("<q", v))[0])
        if kind == 4:
            return "true" if v else "false"
        if kind == 0:
            return "()"
        if kind == 8 and not v:
            return "none"
        if not v:
            return "<unset>"
        if kind == 2:
            # Odd words hold millionths inline; others point to 128 bits (decimal.c).
            n = (v >> 1) * 10**12 if v & 1 else self.word(v + 16) << 64 | self.word(v + 8) & (1 << 64) - 1
            whole, fraction = divmod(abs(n), 10**18)
            tail = f".{fraction:018}".rstrip("0") if fraction else ""
            return f"{'-' if n < 0 else ''}{whole}{tail}"
        if kind == 5:
            data, more = self.data(v)
            text = data.decode("utf-8", "replace")
            if not depth:
                return text + more
            for old, new in (("\\", "\\\\"), ('"', '\\"'), ("\n", "\\n"), ("\r", "\\r"), ("\t", "\\t")):
                text = text.replace(old, new)
            return f'"{text}"{more}'
        if kind == 6:
            length, items = self.word(v + 8), self.word(v + 24)
            shown = [self.show(self.word(items + 8 * i), a, depth + 1) for i in range(min(length, self.limit))]
            if length > self.limit:
                shown.append("...")
            return f"[{', '.join(shown)}]"
        if kind == 7:
            length, keys, values = self.word(v + 8), self.word(v + 24), self.word(v + 32)
            used, gone = self.word(v + 64), self.word(v + 72)
            shown = []
            for i in range(used):
                if gone and self.read(gone + i, 1) != b"\0":
                    continue
                if len(shown) == self.limit:
                    shown.append("...")
                    break
                entry = self.show(self.word(keys + 8 * i), a, depth + 1)
                if self.word(b):  # a set has unit values
                    entry += ": " + self.show(self.word(values + 8 * i), b, depth + 1)
                shown.append(entry)
            return "{" + ", ".join(shown) + "}"
        if kind == 8:
            return self.show(self.word(v + 8), a, depth)
        if kind == 9:
            return self.fields(v + 8, self.word(type + 40), depth)
        if kind == 10:
            variant = self.word(type + 40) + 24 * self.word(v + 8)
            # A wrapper, as in an interface, shows as the value inside.
            if self.word(variant + 8) == 1:
                field = self.word(variant + 16)
                if not self.string(self.word(field)):
                    return self.show(self.word(v + 16), self.word(field + 8), depth)
            return self.fields(v + 16, variant, depth)
        if kind == 11:
            return "function"
        if kind == 12:
            data, more = self.data(v)
            return f"Bytes({data.hex()}{more})"
        return self.string(self.word(type + 8))


def register_gdb(gdb):
    def lookup(value):
        type = value.type
        while type.code == gdb.TYPE_CODE_TYPEDEF:
            if type.name.startswith("ray."):
                return Printer(value, type.name)
            type = type.target()

    class Printer:
        def __init__(self, value, descriptor):
            self.value, self.descriptor = value, descriptor

        def to_string(self):
            try:
                symbol = gdb.lookup_static_symbol(self.descriptor)
                process = gdb.selected_inferior()
                reader = Reader(lambda at, n: bytes(process.read_memory(at, n)))
                return reader.show(int(self.value), int(symbol.value()))
            except (gdb.error, MemoryError, AttributeError) as error:
                return f"<unreadable: {error}>"

    lookup.__name__ = "ray"
    printers = gdb.current_progspace().pretty_printers
    if not any(getattr(p, "__name__", "") == "ray" for p in printers):
        printers.append(lookup)


def lldb_summary(value, _):
    import lldb

    type = value.GetType()
    while type.IsTypedefType() and not type.GetName().startswith("ray."):
        type = type.GetTypedefedType()
    target, process = value.GetTarget(), value.GetProcess()

    def read(at, n):
        error = lldb.SBError()
        data = process.ReadMemory(at, n, error) if n else b""
        if error.Fail():
            raise MemoryError(error.GetCString())
        return data

    try:
        descriptor = target.FindFirstGlobalVariable(type.GetName()).GetValueAsUnsigned()
        return Reader(read).show(value.GetValueAsSigned(), descriptor)
    except MemoryError as error:
        return f"<unreadable: {error}>"


def __lldb_init_module(debugger, _):
    # Every Ray type name is a typedef over one named after its descriptor.
    debugger.HandleCommand(f"type summary add -C yes -x '^ray[.]' -F {__name__}.lldb_summary")


try:
    import gdb
except ImportError:
    pass
else:
    register_gdb(gdb)
