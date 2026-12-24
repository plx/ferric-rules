; A deffunction or method body starts in its own module and gives its caller's
; back, whatever it focused or built.
(defmodule MAIN (export ?ALL))
(deffunction f () (focus A) (build "(defrule from-f =>)") (get-defrule-list))
(defmethod g ((?x INTEGER)) (focus A) (build "(defrule from-g =>)") (get-defrule-list))
(deffunction h () (build "(defmodule X)") (build "(defrule from-h =>)") (get-defrule-list))
(deffunction here () (get-defrule-list))
(defrule start =>
  (printout t (f) (g 1) (h) crlf)
  (build "(defrule from-start =>)")
  (printout t (get-focus-stack) (get-defrule-list) crlf))
(defmodule A (import MAIN ?ALL))
(defrule a0 => (printout t (here) (get-defrule-list) crlf))
