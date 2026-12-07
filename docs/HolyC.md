# HolyC notes

Summary of the TempleOS HolyC documentation, as differences from C.

Sources (read 2026-12-06):

- https://tinkeros.github.io/WbTempleOS/Doc/HolyC.html
- https://tinkeros.github.io/WbTempleOS/Doc/Print.html
- https://tinkeros.github.io/WbTempleOS/Doc/ScopingLinkage.html
- https://tinkeros.github.io/WbTempleOS/Doc/Directives.html

Not covered here: `CompilerOverview`, DolDoc, graphics, and the `::/Demo/*.HC` files.

## Types

| HolyC | C equivalent |
|-------|--------------|
| `U0`  | `void`, but zero size |
| `I8` / `U8` | `char` / `unsigned char` |
| `I16` / `U16` | `short` / `unsigned short` |
| `I32` / `U32` | `int` / `unsigned int` |
| `I64` / `U64` | 64-bit `long` / `unsigned long` |
| `F64` | `double` |

There is no `F32`. There is no type checking. All values are extended to 64-bit when accessed, and intermediate calculations are 64-bit:

```c
I16 i1;
I32 j1;
j1=i1=0x12345678;      //i1 is 0x5678 but j1 is 0x12345678

I32 i4=0x80000000;     //const is loaded into a 64-bit reg var
Print("%X\n",i4>>1);   //0x40000000

I32 i5=-0x80000000;
Print("%X\n",i5>>1);   //0xFFFFFFFFC0000000
```

## Program structure

There is no `main()`. Code outside functions runs at start-up, in order. Code is JIT compiled by default.

```c
U0 Main()
{
  "Hello, TempleOS!\n";
}
Main;
```

## Printing

A string literal alone is a statement and goes to `Print()`. A char constant alone goes to `PutChars()`.

```c
U0 DemoHolyC(U8 drv,U8 *fmt,U8 *name,I64 age)
{
  "Hello World!\n";          //printf("Hello World!\n");
  "%s age %d\n",name,age;    //printf("%s age %d\n",name,age);
  "" fmt,name,age;           //printf(fmt,name,age);
  '' drv;                    //putchar(drv);
  '*';                       //putchar('*');
}
```

A single-quoted constant can hold up to 8 characters: `'ABC'` equals `0x434241`.

`$` is an escape character in source (DolDoc). Write `$$` for a literal dollar sign.

### Format strings

`%[-][0][<width>][.<decimals>][<flags>][h<aux_fmt_num>]<fmt_code>`

Flags: `t` truncate to width, `,` add commas, `$` and `/` modify `%Q`/`%q` escaping.

Codes beyond C:

| Code | Meaning |
|------|---------|
| `%n` | float in engineering notation (exponent multiple of 3); with `h` aux, SI unit letters |
| `%C` | upper-cased char |
| `%h25c` | repeat the char 25 times (`%h*c` takes the count as an arg) |
| `%p` / `%P` | pointer / link to pointer (`%,p` without offset) |
| `%D` / `%T` | date / time, pass a `CDate` |
| `%z` | entry of a text list: pass index first, list second |
| `%Z` | `DefineLstLoad()` entry: pass index first, define name second |
| `%S` | `Define()` entry |
| `%F` | text file by filename |
| `%Q` / `%q` | escape / unescape backslashes and quotes |

### Print family

- `StrPrint(dst,fmt,...)` formats into a buffer. `MStrPrint(fmt,...)` returns a `MAlloc`ed string. `CatPrint(dst,fmt,...)` appends.
- `DocPrint(doc,fmt,...)` writes to a document (the `fprintf` replacement).
- `GrPrint(dc,x,y,fmt,...)` draws text in graphics mode.
- `ExePrint(fmt,...)` compiles and runs a string, returning the last expression's result.
- `StreamPrint(fmt,...)` emits text into the code being compiled; only valid inside `#exe{}`.
- `Adam(fmt,...)` sends code to the Adam task to compile and run.

## Functions

A function with no args, or only default args, can be called without parentheses:

```c
Dir("*");
Dir();
Dir;
```

Default args do not have to be last:

```c
U0 Test(I64 i=4,I64 j,I64 k=5)
{
  Print("%X %X %X\n",i,j,k);
}
Test(,3);
```

Variadic functions get the built-in variables `I64 argc` and `I64 argv[]`:

```c
I64 AddNums(...)
{
  I64 i,res=0;
  for (i=0;i<argc;i++)
    res+=argv[i];
  return res;
}
```

Take a function's address with `&` (for callbacks). `lastclass` as a default arg is set to the class name of the previous arg. Function flags: `interrupt`, `haserrcode`, `public`, `argpop`, `noargpop`.

## Operators

- `` ` `` raises a base to a power.
- `^^` is logical xor.
- Chained comparisons work: `if (13<=age<20)` means `13<=age && age<20`.
- There is no `?:` operator.
- Type casts are postfix. Use `ToI64()`, `ToF64()`, `ToBool()` to convert between int and float explicitly.

Precedence, highest first. This differs from C: shifts bind tightest, and `&`, `^`, `|` bind above `+`, `-`.

```
`,>>,<<
*,/,%
&
^
|
+,-
<,>,<=,>=
==,!=
&&
^^
||
=,<<=,>>=,*=,/=,&=,|=,^=,+=,-=
```

`Option(OPTf_WARN_PAREN,ON)` reports unnecessary parentheses.

## Control flow

There is no `continue`. Use `goto`. Goto labels must not share a name with a global.

### switch

- Always compiled to a jump table, so avoid large sparse case ranges.
- `switch [expr]` skips the bounds check; use only when the value cannot leave the case range.
- Ranges: `case 4...7:`.
- An empty `case:` takes the previous case value plus one (starting at zero).
- `start:` / `end:` group cases into a sub-switch with shared prologue and epilogue. Do not `goto`, `throw` or `return` out of the `start:` prologue.

```c
I64 i;
for (i=0;i<10;i++)
  switch (i) {
    case 0: "Zero ";  break;
    case 2: "Two ";   break;
    case 4: "Four ";  break;
    start:
      "[";
      case 1: "One";  break;
      case 3: "Three";break;
      case 5: "Five"; break;
    end:
      "] ";
      break;
  }
//Zero [One] Two [Three] Four [Five]
```

### Exceptions

`try{} catch{}` and `throw` differ from C++. `throw` is a function taking a char constant of 8 bytes or less. Inside `catch{}`, read it from `Fs->except_ch`, and set `Fs->catch_except=TRUE` to stop the search for a handler. `PutExcept()` is a ready-made handler. Using `try`/`catch` forces all locals in that function to `noreg`.

## Classes and unions

- No `typedef`; use `class`. Only one base class is allowed.
- No bit fields. Use the bit access routines, or sub-int access.
- A `union` behaves like a class: no `union` keyword when referring to it afterwards.
- A type placed before a class or union declaration is the type used when the object is accessed as a whole:

```c
public I64i union I64
{
  I8i i8[8];
  U8i u8[8];
  I16 i16[4];
  U16 u16[4];
  I32 i32[2];
  U32 u32[2];
};

I64 i=0x123456780000DEF0;
i.u16[1]=0x9ABC;
```

- Members named `pad` or `reserved` may repeat within a class.
- Members can carry metadata (`format`, `data`); the compiler's class info is available at run time.
- `offset(classname.membername)` gives a member's offset. `sizeof` and `offset` accept only one level of member.

## Preprocessor

- `#include "file"` only; `<>` is not supported.
- `#define` for constants only; there are no function-like macros.
- `#exe{}` runs code at compile time; `StreamPrint()` inside it inserts text into the source stream. `__DATE__`, `__TIME__`, `__LINE__`, `__FILE__`, `__DIR__` and `__CMD_LINE__` are defined this way.

## Memory

- `MAlloc()` / `Free()`. `Free(NULL)` is allowed.
- `MSize()` returns the real size of a heap object (large allocations round up to a power of two).
- Each task has its own heap. `HeapCtrlInit()` makes an independent heap.
- The stack does not grow (no virtual memory). Allocate large locals from the heap.

## Low level

- Inline `asm {}` blocks. Exported labels use `::`, local labels use `@@`.
- `reg` / `noreg` before a local's name overrides register allocation; a specific register may follow `reg` (`I64 reg R15 i=5, noreg j=4;`). Taking `&i` or using `i.u8[2]` forces `noreg`.
- In asm, reach non-register locals with `&i[RBP]`, and globals or functions with `&`: `MOV RAX,I64 [&glbl_var]`, `CALL I32 &Fun`.
- `lock{}` applies the asm `LOCK` prefix to the instructions inside, for multicore read-modify-write.
- `no_warn var;` suppresses an unused-variable warning.

## Scoping and linkage

In JIT mode, symbols go into the current task's hash table. Lookups fall back to parent tasks' tables, so child tasks inherit symbols. A new symbol overshadows an older one of the same name, which is what lets a file be `#include`d repeatedly during development.

| Keyword | Binds a new function or global var symbol to |
|---------|----------------------------------------------|
| `extern` | an existing symbol of the same name; also makes a forward reference |
| `import` | a same-named symbol resolved at `Load()` time (AOT modules) |
| `_extern` | an existing symbol of a different name (binds HolyC to asm) |
| `_import` | a differently named symbol resolved at `Load()` time |

`Option(OPTf_EXTERNS_TO_IMPORTS,ON)` treats `extern` as `import` and `_extern` as `_import`, so one header works for both JIT and AOT compilation.
