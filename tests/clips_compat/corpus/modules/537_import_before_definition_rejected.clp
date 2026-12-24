; The export names f, which is defined too late for the import.
(defmodule A (export deffunction f))
(defmodule C (import A deffunction f))
(deffunction A::f () 1)
