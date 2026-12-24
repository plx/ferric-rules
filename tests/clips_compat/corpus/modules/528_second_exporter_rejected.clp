; Nor can a module that shares an importer with another one.
(defmodule A (export ?ALL))
(defmodule B (export defglobal ?ALL))
(defmodule C (import A ?ALL) (import B ?ALL))
(defglobal A ?*g* = 1)
(defglobal B ?*g* = 2)
