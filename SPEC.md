# Rose

Lenguaje compilado a binario y pensado para agentes. Archivos `.rose`, compilador **Roseline** (en Rust, con LLVM).

Estado: implementado en Roseline 0.9.0. Lo que aún no existe está en [Fuera de esta versión](#fuera-de-esta-versión).

## Principios

1. Lo familiar gana: un modelo debe acertar a la primera.
2. Lo que puede fallar o tocar el sistema se ve en la firma.
3. Una sola forma de hacer cada cosa.
4. Cada error del compilador dice cómo arreglarlo.

## Valores

```rose
name = "Rose"          // no cambia
mutable total = 0      // cambia
total = total + 1
```

- No existen `let`, `var` ni `const`.
- Una variable sin usar es error. No se puede redeclarar un nombre de un ámbito exterior.
- Semántica de valor: asignar o pasar un valor equivale a copiarlo.

## Tipos

```rose
type UserId = Text
type User { id: UserId, email: Text }
type LoadError = NotFound(id: UserId) | Network(status: Integer)
```

- Básicos: `Text`, `Integer`, `Decimal`, `Float`, `Boolean`.
- `Decimal` es exacto (dinero); `Float` es para cálculo rápido. Un literal como `19.99` es `Decimal` salvo que se pida `Float`.
- Genéricos con `<>`: `List<Item>`, `Map<UserId, User>`.
- Un valor que puede no estar es `User?` y la ausencia es `none`. Hay que comprobarlo con `match` antes de usarlo:

```rose
match find(id) {
  user: User => print(user.email)
  none       => print("no está")
}
```
- Los tipos son nominales.
- Sin clases, `struct`, `null`, sobrecarga ni macros.
- Un desbordamiento de `Integer` o `Decimal` y una división por cero abortan indicando archivo y línea.
- Sin `interface` en esta versión; el polimorfismo son uniones con `match`.

## Funciones

```rose
function load(id: UserId): User fails LoadError
  uses network("api.example.com")
{
  ...
}
```

- Tipos obligatorios en la firma; dentro se infieren.
- Argumentos con nombre obligatorios cuando dos comparten tipo, salvo los pares con un solo orden posible (`start, end`, `from, to`, `minimum, maximum`).
- Bloques siempre con `{}`. Sin `;`.

## Errores

Los errores son valores; no hay excepciones.

```rose
fail NotFound(id: id)                                    // fallar
user = try load(id)                                      // propagar
response = try http.get(url)
  or error => fail Network(status: error.status)         // convertir
data = try files.read(path) or fail Missing(path: path)  // convertir sin usar el error
```

```rose
match try load("42") {
  user: User      => print(user.email)
  NotFound(id)    => print("no existe: {id}")
  Network(status) => print("HTTP {status}")
}
```

`match` es exhaustivo.

## Permisos

`uses` declara lo que una función puede tocar. Sin `uses`, nada.

Lista fija: `console`, `files`, `network`, `environment`, `process`, `clock`, `random`.

- Quien llama debe declarar los permisos de lo que llama.
- `network("host")` se comprueba al compilar si la URL es conocida y en ejecución si es dinámica.
- Sin FFI en esta versión: nada puede saltarse los permisos.

## Memoria

Invisible: conteo de referencias insertado por el compilador, con mutación en el sitio cuando hay un solo dueño. Sin GC, `weak` ni ciclos. Las tareas no comparten memoria.

## Concurrencia

Sin `async` ni `await`.

```rose
parallel {
  user = try load("42")
  orders = try loadOrders("42")
}
```

El bloque termina cuando acaban todas las tareas. Si una falla, se cancelan las demás.

## Módulos y paquetes

```rose
import std.http        // librería estándar
import app.users       // este proyecto, desde la raíz
import stripe          // dependencia
```

Un archivo es un módulo, se usa con su prefijo y `public` marca lo que expone. Sin `*`, rutas relativas, reexports ni imports por defecto.

```toml
# roseline.toml
[dependencies]
stripe = { git = "https://github.com/someone/stripe-rose", version = "2.1.0", allow = ["network:api.stripe.com"] }
```

```bash
roseline add github.com/someone/stripe-rose@2.1.0
```

`add` descarga el paquete, muestra los permisos que pide, lo apunta en `roseline.toml` y fija su hash en `roseline.lock`. `check` y `build` descargan lo que falte y verifican el hash. Los paquetes se guardan una vez en `~/.cache/roseline/<hash>/`, de solo lectura; no hay `rose_modules`.

Sin registro al principio. El hash va en `roseline.lock`, hay una sola versión de cada paquete y no hay scripts de instalación. Una dependencia no puede exceder su `allow`.

## Documentación y tests

`///` con Markdown, sin etiquetas. Sus ejemplos se compilan.

```rose
test "un usuario inexistente da NotFound" uses network("api.example.com") {
  expect load("0") fails NotFound
}
```

## Toolchain

Un binario: `roseline new | add | check | test | run | build | format | doc`.

`check` no usa LLVM y admite `--json`. No hay linter aparte.

## Sentencias y operadores

`if`/`else`, `for x in lista`, `for i in range(0, n)`, `while`, `break`, `continue`, `return`, `match`, `parallel`. `_ = expresión` descarta un resultado; dejarlo sin usar es error.

Operadores: `+ - * / %`, `== != < <= > >=`, `&& || !`. El texto se une con interpolación (`"{a}{b}"`), no con `+`. Los parámetros no son mutables: `mutable copia = parametro`.

Conversiones: `Text(x)`, `Integer(x)`, `Decimal(x)`, `Float(x)`. Un tipo nominal se crea y se deshace igual: `UserId("1")`, `Text(id)`. Un literal se adapta solo al tipo esperado.

## Librería estándar

Sin import: `print` (permiso `console`), `range`.

| Tipo | Miembros |
|---|---|
| `Text` | `length`, `contains`, `startsWith`, `endsWith`, `split`, `trim`, `toUpperCase`, `toLowerCase`, `replace`, `slice`, `toInteger`, `toDecimal`, `toFloat` |
| `List<T>` | `length`, `[i]`, `get`, `contains`, `join`, `push`, `pop` |
| `Map<K, V>` | `length`, `[k]`, `get`, `has`, `keys`, `remove` |

| Módulo | Funciones | Permiso |
|---|---|---|
| `std.http` | `get`, `post` | `network` |
| `std.json` | `encode` (y `response.json<T>()`) | |
| `std.files` | `read`, `write`, `exists`, `remove`, `list` | `files` |
| `std.environment` | `get` | `environment` |
| `std.process` | `run`, `arguments`, `exit` | `process` |
| `std.clock` | `now`, `sleep` | `clock` |
| `std.random` | `integer` | `random` |

Errores de la librería: `HttpError { status, message }`, `JsonError { message }`, `FileError { path, message }`, `ProcessError { message }`.

## Fuera de esta versión

Funciones genéricas propias, funciones anónimas, `interface`, FFI, `match` como expresión, registro de paquetes, LSP, `check` incremental.

## Límites conocidos

- `Decimal` guarda 6 decimales y llega a unos ±9,2 billones.
- `parallel` cancela de forma cooperativa: la red, los archivos, los procesos y `clock.sleep` se interrumpen; un bucle de cálculo puro no.
- `toUpperCase` y `toLowerCase` solo cambian letras ASCII.
- La recursión muy profunda agota la pila y el programa se cierra sin mensaje.
