# Arquitectura

```
.rose ─ syntax ─ check ─ hir ─ codegen ─ LLVM IR ─ clang ─ binario
                                                     └ runtime (C)
```

| Crate | Sabe de | No sabe de |
|---|---|---|
| `source` | archivos, posiciones, diagnósticos | el lenguaje |
| `syntax` | texto a árbol | tipos |
| `format` | estilo | tipos |
| `hir` | programa tipado y análisis de último uso | sintaxis, LLVM |
| `check` | nombres, tipos, errores, permisos | LLVM, disco |
| `codegen` | propiedad de referencias, LLVM IR | sintaxis, permisos |
| `runtime` | memoria, colecciones, JSON, HTTP, tareas | el compilador |
| `project` | manifiesto, workspaces, paquetes, hooks | tipos, LLVM |
| `roseline` | los comandos | |

## Contratos

Criterio (acoplamiento equilibrado): lo que comparte mucho conocimiento vive junto; lo lejano o volátil se une por un contrato pequeño.

- **`check` a `codegen`: `hir`.** El backend nunca ve el árbol sintáctico. Cambiar la sintaxis no toca el backend.
- **`codegen` a `runtime`: ABI de C.** Todo valor ocupa 64 bits; los descriptores de tipo describen cómo liberar, comparar, mostrar y decodificar. Un tipo nuevo de datos no exige generar código específico.
- **`project` a `check`: `Input`.** El checker no lee disco.

`codegen` y `runtime` comparten el formato de los objetos en memoria (`crates/runtime/c/rose.h`). Es acoplamiento fuerte a propósito: cambian juntos.

## Memoria

Cada referencia tiene un dueño: una variable, un valor temporal o una colección. Las salidas tempranas liberan todos los huecos de la función (vaciar un hueco lo pone a cero). `hir/moves.rs` marca el último uso para transferir en vez de copiar, y las escrituras copian solo si hay más de un dueño.

## Decisiones

- **LLVM IR en texto y `clang`**, en vez de enlazar LLVM: sin `llvm-devel` ni dependencia de su versión. Coste: lanzar un proceso.
- **Contador siempre atómico.** Simple y correcto con `parallel`. Optimizable.
- **Análisis de último uso conservador en bucles.**
