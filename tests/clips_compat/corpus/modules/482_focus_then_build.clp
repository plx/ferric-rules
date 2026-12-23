; `focus` also makes its module current, even when that module is already on
; top, so a later `build` defines into it. The next rule starts in its own.
(defmodule MAIN (export ?ALL))
(deftemplate go)
(defrule start =>
  (build "(defrule before (go) => (printout t \"before\" crlf))")
  (focus A)
  (build "(defrule newr (go) => (printout t \"newr\" crlf))")
  (printout t "A" (get-defrule-list A) " MAIN" (get-defrule-list MAIN) crlf)
  (assert (go)))
(defrule end (declare (salience -10)) =>
  (build "(defrule late (go) => (printout t \"late\" crlf))")
  (printout t "A" (get-defrule-list A) " MAIN" (get-defrule-list MAIN) crlf))
(deffunction build-on-top () (focus A) (build "(defrule on-top (go) => (printout t \"on-top\" crlf))"))
(defmodule A (import MAIN ?ALL))
(defrule a0 (go) => (printout t "a0" crlf) (build-on-top))
