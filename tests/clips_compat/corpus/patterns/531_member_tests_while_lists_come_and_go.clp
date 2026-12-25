; Which value is in no list, or in some list, while the number of lists grows and shrinks.
(deftemplate path (slot id) (multislot nodes))
(deffacts lists
  (list 1 2 3) (list 2 3 4) (list 3 4 5) (list 9 9) (list) (list 1.0 "2" x)
  (path (id 0) (nodes 1 5 9)) (path (id 1) (nodes 2 5 8)) (path (id 2)))
(deffacts values
  (value 1) (value 2) (value 3) (value 5) (value 9) (value x) (value "2") (value 20) (value 30))
(defrule in-no-list
  (value ?x) (not (list $? ?x $?)) => (printout t "in no list " ?x crlf))
(defrule in-a-list-after-the-first
  (value ?x) (exists (list ? $? ?x $?)) => (printout t "after the first " ?x crlf))
(defrule on-another-path
  (value ?x) (path (id ?i) (nodes ?x $?)) (not (path (id ~?i) (nodes $? ?x $?)))
  => (printout t "only on " ?i ": " ?x crlf))
(deffunction grow (?from ?to)
  (loop-for-count (?i ?from ?to) do
    (assert (list ?i (+ ?i 1) (mod ?i 7)))
    (assert (path (id ?i) (nodes (mod ?i 10) ?i (+ ?i 1))))))
(deffunction shrink (?from ?to)
  (do-for-all-facts ((?l list)) (and (<> 0 (length$ ?l:implied)) (integerp (nth$ 1 ?l:implied)) (<= ?from (nth$ 1 ?l:implied) ?to))
    (retract ?l))
  (do-for-all-facts ((?p path)) (<= ?from ?p:id ?to) (retract ?p)))
(deffunction walk (?id $?nodes)
  (progn$ (?node ?nodes)
    (do-for-fact ((?p path)) (= ?p:id ?id) (modify ?p (nodes ?p:nodes ?node)))))
