; A slot may be called break or bind, also in the facts of a condition.
(deftemplate task (slot break) (slot bind) (slot if))
(deffacts start (a 1) (a 2))
(defrule in-test
  (a ?x)
  (test (progn (if FALSE then (assert (task (break ?x) (if 1)))) (> ?x 1)))
  =>
  (printout t "in-test " ?x crlf))
(defrule in-constraint
  (a ?x&:(progn (loop-for-count (?i 1 2) do (if (> ?i 5) then (assert (task (bind ?i))))) (< ?x 2)))
  =>
  (printout t "in-constraint " ?x crlf))
(defrule in-group
  (a ?x)
  (not (and (a ?y&:(> ?y ?x)) (test (progn (if FALSE then (assert (task (break 1)))) TRUE))))
  =>
  (printout t "in-group " ?x crlf))
