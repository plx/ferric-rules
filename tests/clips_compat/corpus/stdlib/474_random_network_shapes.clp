; What counts is an activation, not a fact: a match, an or branch, or a negation that holds again.
(deftemplate p (slot n))
(deftemplate q (slot n))
(defrule start
  =>
  (seed 42)
  (bind ?p (assert (p (n 1))))
  (printout t "or, exists, not " (random) crlf)
  (bind ?q (assert (q (n 1))))
  (printout t "join, or " (random) crlf)
  (retract ?q)
  (printout t "not again " (random) crlf)
  (retract ?p)
  (printout t "end " (random) crlf)
  (halt))
(defrule join (p (n ?n)) (q (n ?n)) => )
(defrule either (or (p (n ?n)) (q (n ?n))) => )
(defrule some (exists (p (n ?))) => )
(defrule without (p (n ?n)) (not (q (n ?n))) => )
