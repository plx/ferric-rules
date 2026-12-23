;; A defglobal cannot name a module that does not exist.
;; Level: boundary
;; Covers: modules, defglobal, missing-module
(defglobal NOPE ?*x* = 1)
