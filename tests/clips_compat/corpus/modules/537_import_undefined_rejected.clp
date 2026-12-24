; A exports everything, but has no deftemplate q1.
(defmodule A (export ?ALL))
(defmodule C (import A deftemplate q1))
