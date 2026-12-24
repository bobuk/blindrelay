# Changelog

## Unreleased

The first version, 0.1.0. The code comes from the relay of CM, made general:

- each product has its own prefix of the pairing code, and the code of another product is refused;
- the kind of a device is any word, and a daemon learns which offer a device came with;
- one server gives the pages of several products, each on its own host name;
- behind a proxy the limit of connections counts the real address of a client, not the proxy's;
- a check of the way to the daemon is answered by the library, not by the product.
