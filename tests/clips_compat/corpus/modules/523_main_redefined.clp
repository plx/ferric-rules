; A ?NONE specification adds nothing to MAIN's lists, so MAIN can be redefined
; after it.
(defmodule MAIN)
(defmodule MAIN (export ?NONE))
(defmodule MAIN (export deftemplate ?NONE) (export deffunction ?NONE))
(defmodule MAIN (export ?ALL))
(deffunction shared () MAIN)
(defmodule A (import MAIN deffunction shared))
(defrule A::r (declare (auto-focus TRUE)) => (printout t (shared) crlf))
