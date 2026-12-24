; assert-string and eval refuse a relation that would conflict. The rule goes on
; after assert-string, and each module keeps its declarations.
(defmodule MAIN (export ?ALL))
(defmodule A (import MAIN ?ALL))
(deffacts A::d (p 1) (own 2))
(defrule A::r (own ?x) => (assert (p ?x)))
(defrule MAIN::s =>
  (printout t (assert-string "(q 1)") crlf)
  (printout t (get-deftemplate-list *) crlf)
  (assert-string "(p 3)")
  (printout t "goes on" crlf))
