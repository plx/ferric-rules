;; Queries are the same when they differ only in the names of parameters, loop
;; variables and fact-query members.
;; Level: boundary
;; Covers: defmethod, method redefinition, parameter queries
(defglobal ?*a* = TRUE ?*b* = TRUE)
(deftemplate item (slot n))
(deffacts items (item (n 1)))
(defmethod fact ((?x INTEGER (any-factp ((?f item)) (= ?f:n ?x)))) one)
(defmethod fact ((?y INTEGER (any-factp ((?k item)) (= ?k:n ?y)))) two)
(defmethod loop ((?x INTEGER (progn$ (?i (create$ 0)) (> ?x ?i)))) one)
(defmethod loop ((?x INTEGER (progn$ (?j (create$ 0)) (> ?x ?j)))) two)
(defmethod other ((?x (eq ?y 2)) (?y INTEGER)) one)
(defmethod other ((?y (eq ?x 2)) (?x INTEGER)) two)
(defmethod other ((?x (eq ?x 1)) (?y INTEGER)) three)
(defmethod global ((?x INTEGER ?*a*)) one)
(defmethod global ((?x INTEGER ?*b*)) two)
(defmethod number ((?x INTEGER (= ?x 1))) one)
(defmethod number ((?x INTEGER (= ?x 1.0))) two)
(defrule r =>
  (printout t (fact 1) " " (loop 1) " " (other 1 2) " " (global 1) " " (number 1) crlf))
