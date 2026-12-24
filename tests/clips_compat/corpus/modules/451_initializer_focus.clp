; A reset clears the focus stack before the initializers run, so theirs remains.
(defmodule MAIN (export ?ALL))
(defmodule A (import MAIN ?ALL))
(defglobal MAIN ?*f* = (focus A))
(deffacts A::a (current))
(defrule A::first => (printout t "A " (get-focus-stack) crlf))
(defrule MAIN::second => (printout t "MAIN " (get-focus-stack) crlf))
