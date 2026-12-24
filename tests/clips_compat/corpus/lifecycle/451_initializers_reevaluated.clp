; Each reset evaluates the initializers again, before the initial fact and the deffacts.
(deftemplate item (slot v))
(defglobal ?*g* = (gensym*) ?*h* = (gensym*))
(defglobal ?*f* = (assert (item (v 9))))
(defglobal ?*n* = (length$ (find-all-facts ((?i item)) TRUE)))
(deffacts seed (item (v 1)))
(defrule show =>
  (printout t ?*g* " " ?*h* " f-" (fact-index ?*f*) " live=" (fact-existp ?*f*)
              " v=" (fact-slot-value ?*f* v) " n=" ?*n* crlf)
  (bind ?*g* changed))
(defrule initial ?f <- (initial-fact) => (printout t "initial f-" (fact-index ?f) crlf))
(defrule seeded ?f <- (item (v 1)) => (printout t "seeded f-" (fact-index ?f) crlf))
