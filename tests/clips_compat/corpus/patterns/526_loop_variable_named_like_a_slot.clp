; In a condition too, a loop inside the query of `?x` that binds `?x:n` hides the
; slot `n` of the member.
(deftemplate item (slot n) (slot m))
(deffacts seed (item (n 7) (m 8)) (go 7))

(defrule slot
  (go ?)
  (test (any-factp ((?x item)) (progn$ (?x:m (create$ a FALSE)) (eq ?x:n 7))))
  =>
  (printout t "slot" crlf))

(defrule never-variable
  (go ?)
  (test (any-factp ((?x item)) (progn$ (?x:n (create$ a FALSE)) ?x:n)))
  =>
  (printout t "variable" crlf))

(defrule never-index
  (go ?v&:(any-factp ((?x item)) (foreach ?x:n (create$ 7 8) (eq ?x:n-index ?v))))
  =>
  (printout t "index" crlf))

(defrule query-in-loop
  (declare (salience -1))
  (go ?v&:(progn$ (?x:n (create$ 1 2)) (any-factp ((?x item)) (eq ?x:n ?v))))
  =>
  (printout t "query in loop" crlf))

(defrule find
  (declare (salience -2))
  (go ?v)
  (test (eq 1 (length$ (find-all-facts ((?x item))
                (foreach ?x:n (create$ 6 7) (eq ?x:n ?v))))))
  =>
  (printout t "find" crlf))
