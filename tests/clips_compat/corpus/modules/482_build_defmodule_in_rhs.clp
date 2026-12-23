; A `defmodule` that a rule builds stays current until the rule ends or resets
; the engine. The rest of the rule after a reset runs in MAIN.
(defmodule MAIN (export ?ALL))
(deffacts d (once))
(defrule start (once) =>
  (undeffacts d)
  (build "(defmodule B)")
  (build "(defrule b1 =>)")
  (printout t (get-defrule-list) (get-defrule-list *) crlf)
  (reset)
  (build "(defrule after-reset =>)")
  (printout t (get-defrule-list) (get-defrule-list *) crlf))
(defrule last (declare (salience -10)) => (printout t "last " (get-defrule-list) crlf))
