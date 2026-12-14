# Misclassified interaction

The CI adapter labels the combined failure as an interaction. PR 1 passes alone. PR 2 fails alone and the target passes the same test. The engine evicts PR 2 after that evidence and re-tests PR 1 before landing it.
