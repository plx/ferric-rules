; A loop binds `?x:n` by the whole name, which hides the slot `n` of the member
; `?x` of a query around the loop. A query inside the loop hides the variable.
(deftemplate item (slot n) (slot m))
(deffacts seed (item (n 7) (m 8)))

(deffunction in-query ()
  (do-for-all-facts ((?x item)) TRUE
    (loop-for-count (?x:n 1 2) do (printout t ?x:n " " $?x:n " " ?x:m crlf))
    (progn$ (?x:n (create$ a ?x:n)) (printout t ?x:n " " ?x:n-index crlf))
    (foreach ?x:n (create$ c d) do (printout t ?x:n " " ?x:n-index crlf))
    (progn$ (?x (create$ e f)) (printout t ?x " " ?x:n crlf))
    (printout t ?x:n crlf)))

(defrule in-query-of-rule
  (declare (salience 1))
  =>
  (in-query)
  (do-for-all-facts ((?x item)) (foreach ?x:n (create$ FALSE TRUE) ?x:n)
    (loop-for-count (?x:n 3 4) do
      (progn$ (?x:m (create$ g h))
        (switch ?x:n
          (case 3 then (printout t "three " ?x:m crlf))
          (default (printout t ?x:n " " ?x:m " " ?x:m-index crlf)))))))

(defrule around-query
  =>
  (progn$ (?x:n (create$ i j))
    (do-for-all-facts ((?x item)) TRUE (printout t ?x:n " "))
    (do-for-all-facts ((?y item)) TRUE (printout t ?x:n " " ?y:n " "))
    (printout t ?x:n crlf)))
