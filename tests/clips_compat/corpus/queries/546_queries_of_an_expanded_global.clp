; The templates of a query member and its condition can be the fields of a global.
(deftemplate a (slot v))
(deftemplate b (slot v))
(deftemplate c (slot v))
(defglobal ?*ab* = (create$ a b) ?*none* = (create$) ?*yes* = (create$ TRUE) ?*no* = (create$ FALSE) ?*add* = (create$ 10 20))
(deffunction values ($?facts) (bind ?r (create$)) (progn$ (?f ?facts) (bind ?r ?r (fact-slot-value ?f v))) ?r)
(deffacts start (a (v 1)) (b (v 2)) (c (v 3)) (a (v 4)))
(defrule find
   (declare (salience 5))
   =>
   (printout t (values (expand$ (find-all-facts ((?f $?*ab*)) TRUE))) crlf)
   (printout t (values (expand$ (find-all-facts ((?f c (expand$ ?*ab*))) (> ?f:v 1)))) crlf)
   (printout t (values (expand$ (find-fact ((?f b) (?g $?*ab*)) (> ?g:v ?f:v)))) crlf)
   (printout t (find-all-facts ((?f $?*none*)) TRUE) (any-factp ((?f $?*ab*)) (> ?f:v 3)) (any-factp ((?f $?*none*)) TRUE) crlf)
   (printout t (any-factp ((?f a)) $?*yes*) (any-factp ((?f a)) $?*no*) (any-factp ((?f a)) $?*none*) crlf))
(defrule do
   =>
   (do-for-all-facts ((?f $?*ab*)) TRUE (printout t ?f:v " " (+ $?*add* ?f:v) crlf))
   (delayed-do-for-all-facts ((?f $?*ab*)) (= ?f:v (- 21 $?*add*) ) (printout t never crlf))
   (do-for-fact ((?f c $?*none*)) $?*yes* (printout t "c " ?f:v crlf))
   (printout t (do-for-fact ((?f a)) $?*no* (printout t never crlf)) crlf))
(defrule condition
   (declare (salience -5))
   (phase 1)
   (test (any-factp ((?f $?*ab*)) (= ?f:v 4)))
   =>
   (printout t "condition" crlf))
(defrule phase (declare (salience -5)) => (assert (phase 1)))
