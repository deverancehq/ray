# Rose

Lenguaje compilado a binario nativo y pensado para agentes. Compilador y herramientas: **Roseline**.

```rose
function main() uses console {
  print("hola")
}
```

- Lo que puede fallar (`fails`) o tocar el sistema (`uses`) está en la firma.
- Sin `null`, excepciones, clases ni anotaciones de memoria.
- Cada error del compilador dice cómo arreglarlo, también en JSON.

La referencia del lenguaje está en [SPEC.md](SPEC.md) y la arquitectura en [docs/architecture.md](docs/architecture.md).

## Instalar

Necesita Linux, `clang` y Rust. `git` para dependencias y `libcurl` para `std.http`.

```bash
cargo install --path crates/roseline
```

## Usar

```bash
roseline new hola
```

```bash
cd hola && roseline run
```

`roseline help` lista los comandos.

## Desarrollar

```bash
cargo test
```

Los programas de `tests/programs` se compilan y ejecutan con AddressSanitizer y detector de fugas; los de `tests/rejected` deben fallar con el código de su primera línea.

Variables útiles: `ROSELINE_CACHE`, `ROSELINE_SANITIZE`, `ROSE_LEAKCHECK`.
