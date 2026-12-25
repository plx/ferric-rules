; A partial match that goes because a condition in it has lost its support still takes what
; a group releases until its own turn comes, and passes it on. A rule that has fired is
; activated once more then.
(defglobal ?*tests* = 0)
(deffunction tested () (bind ?*tests* (+ ?*tests* 1)) TRUE)
(defrule zero (not (a ?)) => (printout t "zero" crlf))
(defrule one (not (and (exists (a ?)) (exists (exists (a ?) (a ?)) (c ?))))
             (not (and (exists (not (c ?)) (a ?)) (a 2)))
  => (printout t "one" crlf))
(defrule two (not (and (exists (a ?)) (exists (not (and (b ?) (d ?))) (e ?))))
  => (printout t "two" crlf))
(defrule three (f ?x) (not (and (exists (g ?) (h ?)) (exists (exists (not (c ?x)) (c ?x)) (test (<= ?x ?x)))))
  (test (tested))
  => (printout t "three " ?x " after " ?*tests* crlf))
