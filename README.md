# dominomap

**A local Rust tool in development to help coding assistants trace a button click to SQL and find which screens a database change could affect.**

The project is in design. There is no executable yet. Start with the [planned commands](docs/specs/overview.md#purpose).

## Why

A search for a column name can miss the button that triggers a stored procedure. dominomap aims to show the calls in between and identify gaps in the evidence.

## Results

The goal is two fewer wrong or incomplete answers across ten questions compared with text search alone. This has not been measured yet.

## Documentation

- [Scope and evidence rules](docs/specs/overview.md)
- [Design decisions](docs/specs/decisions.md)

## License

[MIT](https://opensource.org/license/mit)
