; `?i:n` and `?j:n` are variables of the outer loops, not slots of `?i` and `?j`.
(deftemplate t (slot n))
(deffacts d (t (n 5)) (item 1))
(deffunction positive (?n) (> ?n 0))
(defrule one
  (item ?x&:(progn$ (?i:n (create$ 1)) (progn$ (?i (create$ 0)) (positive ?i:n))))
  => (printout t "one " ?x crlf))
(defrule two
  (item ?x&:(progn$ (?j:n (create$ -1)) (progn$ (?j (create$ 0)) (positive ?j:n))))
  => (printout t "two " ?x crlf))
(defrule member
  (item ?x&:(any-factp ((?i t)) (progn$ (?i (create$ 0)) (positive ?i:n))))
  => (printout t "member " ?x crlf))
(defrule loop
  (item ?x&:(any-factp ((?i t)) (progn$ (?i:n (create$ -1)) (positive ?i:n))))
  => (printout t "loop " ?x crlf))
