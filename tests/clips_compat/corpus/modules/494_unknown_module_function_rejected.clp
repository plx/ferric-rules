;; A deffunction cannot name a module that does not exist.
;; Level: boundary
;; Covers: modules, deffunction, qualified-names, missing-module
(deffunction NOPE::f () 1)
