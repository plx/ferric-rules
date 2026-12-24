; Listing commands work in a test CE and see the facts and activations that
; exist when the match reaches it. A rule cannot be removed there, but a
; deffacts can.
(deffacts gone (c))
(deffacts start (go))
(defrule start (declare (salience 10)) (go) => (assert (a 1)) (assert (b)) (assert (a 2)))
(defrule first (b) => (printout t "first" crlf) (assert (a 3)))
(defrule listing (a ?x)
  (test (progn (printout t "a " ?x crlf) (agenda) (rules) (list-focus-stack) (facts) TRUE))
  => (printout t "listing " ?x crlf))
(defrule removal (a 2)
  (test (progn
    (undefrule nosuch) (undeffacts nosuch)
    (undefrule first) (undefrule *)
    (undeffacts gone) (undeffacts gone)
    (ppdefrule nosuch) (agenda NOWHERE) (load "no/such/file.clp") TRUE))
  => (printout t "removal" crlf))
