(defmodule A (export ?ALL))
(defmodule C (import A defclass foo))
